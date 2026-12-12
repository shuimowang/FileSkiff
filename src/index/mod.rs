use crate::i18n::t;
mod scan;
mod store;
mod usn;

use crate::files::Entry;
use notify::{
    Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver, SyncSender},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use store::{DirSnapshot, FileChange, Store};
use usn::{Checkpoint, Journal};

const BATCH_FILES: usize = 5_000;
const BATCH_DIRS: usize = 160;
const WATCH_RETRY: Duration = Duration::from_secs(3);
const FALLBACK_INTERVAL: Duration = Duration::from_secs(180);

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Request {
    action: Option<String>,
    query: String,
    offset: usize,
    limit: Option<usize>,
    show_hidden: bool,
    show_protected: bool,
    include_count: bool,
    // Restricts this query, never the persisted index or the background worker.
    scope: Option<PathBuf>,
    scopes: Option<Vec<PathBuf>>,
}

enum Work {
    Changed(Event),
    Wake,
}

struct State {
    count: u64,
    version: u64,
    building: bool,
    passive: bool,
    skipped: usize,
    journal_roots: usize,
    error: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            count: 0,
            version: 0,
            building: true,
            passive: false,
            skipped: 0,
            journal_roots: 0,
            error: None,
        }
    }
}

struct Shared {
    stopped: AtomicBool,
    force: AtomicBool,
    overflow: AtomicBool,
    state: Mutex<State>,
}

pub struct IndexService {
    database: PathBuf,
    scopes: Vec<PathBuf>,
    reader: Mutex<Option<Store>>,
    shared: Arc<Shared>,
    commands: SyncSender<Work>,
    worker: Option<JoinHandle<()>>,
}

impl IndexService {
    pub fn new(database: PathBuf, scopes: Vec<PathBuf>, excluded: PathBuf) -> Self {
        let (send, receive) = mpsc::sync_channel(2048);
        let shared = Arc::new(Shared {
            stopped: AtomicBool::new(false),
            force: AtomicBool::new(false),
            overflow: AtomicBool::new(false),
            state: Mutex::new(State::default()),
        });
        let start = Worker {
            database: database.clone(),
            private_files: private_files(&database),
            scopes: scopes.clone(),
            excluded,
            shared: Arc::clone(&shared),
            events: receive,
            commands: send.clone(),
        };
        let worker = thread::Builder::new()
            .name("qingyu-native-index".into())
            .spawn(move || start.run());
        if let Err(error) = &worker {
            if let Ok(mut state) = shared.state.lock() {
                state.building = false;
                state.error = Some(crate::i18n::fmt!(
                    "无法启动本机索引：{error}",
                    "Could not start the local index: {error}"; error
                ));
            }
        }
        Self {
            database,
            scopes,
            reader: Mutex::new(None),
            shared,
            commands: send,
            worker: worker.ok(),
        }
    }

    pub fn request(&self, args: &Value) -> Result<Value, String> {
        let request: Request = serde_json::from_value(args.clone())
            .map_err(|_| t("本机索引请求无效。", "Invalid local index request."))?;
        if let Some(scopes) = &request.scopes {
            let mut current: Vec<_> = self.scopes.iter().map(|p| path_key(p)).collect();
            let mut desired: Vec<_> = scopes.iter().map(|p| path_key(p)).collect();
            current.sort();
            desired.sort();
            current.dedup();
            desired.dedup();
            if current != desired {
                return Err(t(
                    "重新打开青屿后可更改索引范围。",
                    "Restart FileSkiff to change the indexing scope.",
                )
                .into());
            }
        }
        let action = request.action.as_deref().unwrap_or("search");
        if action == "rebuild" {
            self.shared.force.store(true, Ordering::Release);
            if let Ok(mut state) = self.shared.state.lock() {
                state.building = true;
            }
            let _ = self.commands.try_send(Work::Wake);
            return self.status(Vec::new(), false, None);
        }
        if action == "status" {
            return self.status(Vec::new(), false, None);
        }
        if action != "search" {
            return Err(t("无法识别本机索引操作。", "Unknown local index operation.").into());
        }
        let query = request.query.trim();
        if query.len() > 16_384 || query.encode_utf16().count() > 4096 {
            return Err(t("搜索文本过长。", "The search query is too long.").into());
        }
        let limit = request.limit.unwrap_or(200);
        if !(1..=500).contains(&limit) || request.offset > 10_000_000 {
            return Err(t(
                "搜索页码或每页数量无效。",
                "The search page or page size is invalid.",
            )
            .into());
        }
        if query.is_empty() {
            return self.status(Vec::new(), false, request.include_count.then_some(0));
        }
        let mut channel = self.reader.lock().map_err(|_| {
            t(
                "本机索引读取正忙。",
                "The local index is busy. Try again in a moment.",
            )
        })?;
        if channel.is_none() {
            if !self.database.is_file() {
                return self.status(Vec::new(), false, request.include_count.then_some(0));
            }
            match Store::reader(&self.database) {
                Ok(reader) => *channel = Some(reader),
                Err(error) => {
                    if self
                        .shared
                        .state
                        .lock()
                        .map(|s| s.building)
                        .unwrap_or(false)
                    {
                        return self.status(Vec::new(), false, request.include_count.then_some(0));
                    }
                    return Err(error);
                }
            }
        }
        let database = channel.as_ref().expect("reader was opened");
        let page = database.search_request(&request, limit)?;
        let mut response = self.status(page.items, page.has_more, page.count)?;
        response["scopeCovered"] = page.scope_covered.into();
        Ok(response)
    }

    fn status(
        &self,
        entries: Vec<Entry>,
        has_more: bool,
        count: Option<u64>,
    ) -> Result<Value, String> {
        let state = self
            .shared
            .state
            .lock()
            .map_err(|_| t("本机索引状态不可用。", "Local index status is unavailable."))?;
        let mut label = if state.building {
            t("正在更新本机索引", "Updating local index").to_owned()
        } else {
            t("本机索引", "Local index").to_owned()
        };
        if state.count == 1 {
            label.push_str(t(" · 1 项", " · 1 item"));
        } else {
            label.push_str(&crate::i18n::fmt!(" · {} 项", " · {} items", state.count));
        }
        if state.journal_roots > 0 {
            label.push_str(&crate::i18n::fmt!(
                " · NTFS 日志已核对 {} 个位置",
                " · NTFS journals checked: {}",
                state.journal_roots
            ));
        }
        if state.passive {
            label.push_str(t(" · 由其他窗口维护", " · Updated by another window"));
        }
        if state.skipped > 0 {
            label.push_str(&crate::i18n::fmt!(
                " · {} 个目录无法读取",
                " · Unreadable folders: {}",
                state.skipped
            ));
        }
        if let Some(error) = &state.error {
            label.push_str(&format!(" · {error}"));
        }
        let items = entries
            .into_iter()
            .map(|entry| {
                json!({
                    "name":entry.name, "path":entry.path, "isDir":entry.is_dir,
                    "size":entry.size.unwrap_or(0), "modifiedUnixMs":entry.modified.unwrap_or(0),
                    "hidden":entry.attributes & 2 != 0, "system":entry.attributes & 4 != 0
                })
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"items":items,"hasMore":has_more,"count":count,"status":label,"version":state.version,
            "indexedCount":state.count,"building":state.building,"journalRoots":state.journal_roots,"error":null}),
        )
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
        let _ = self.commands.try_send(Work::Wake);
        // Filesystem calls may block on offline devices. Do not wait on the UI
        // thread; SQLite commits and checkpoints define the restart boundary.
        if let Some(worker) = self.worker.take() {
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
    }
}

struct Worker {
    database: PathBuf,
    private_files: Vec<PathBuf>,
    scopes: Vec<PathBuf>,
    excluded: PathBuf,
    shared: Arc<Shared>,
    events: Receiver<Work>,
    commands: SyncSender<Work>,
}

struct Watch {
    attached: bool,
    retry: Instant,
    fallback: Instant,
}

impl Worker {
    fn run(self) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentThread() -> *mut std::ffi::c_void;
            fn SetThreadPriority(thread: *mut std::ffi::c_void, priority: i32) -> i32;
        }
        unsafe { SetThreadPriority(GetCurrentThread(), -1) };
        let Some(_lease) = self.lease() else {
            return;
        };
        while !self.stop() {
            match self.maintain() {
                Ok(()) => break,
                Err(error) => {
                    self.set_state(|state| {
                        state.error = Some(error);
                        state.building = false;
                    });
                    let _ = self.events.recv_timeout(Duration::from_secs(1));
                }
            }
        }
    }

    fn stop(&self) -> bool {
        self.shared.stopped.load(Ordering::Acquire)
    }

    fn lease(&self) -> Option<File> {
        let result = self
            .database
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|_| {
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(self.database.with_extension("owner"))
            });
        let handle = match result {
            Ok(handle) => handle,
            Err(error) => {
                self.set_state(|s| {
                    s.building = false;
                    s.error = Some(crate::i18n::fmt!(
                        "索引目录不可用：{error}",
                        "Index folder unavailable: {error}"; error
                    ));
                });
                return None;
            }
        };
        while !self.stop() {
            if handle.try_lock().is_ok() {
                self.set_state(|s| {
                    s.passive = false;
                    s.building = true;
                });
                return Some(handle);
            }
            self.set_state(|s| {
                s.passive = true;
                s.building = false;
            });
            if let Ok(reader) = Store::reader(&self.database) {
                self.progress(&reader);
            }
            let _ = self.events.recv_timeout(Duration::from_millis(500));
        }
        None
    }

    fn roots(&self) -> Vec<PathBuf> {
        let mut roots = if self.scopes.is_empty() {
            scan::fixed_roots()
        } else {
            self.scopes.clone()
        };
        roots.sort_by_key(|p| (p.components().count(), path_key(p)));
        let mut unique: Vec<PathBuf> = Vec::new();
        for path in roots {
            if !unique.iter().any(|parent| within(&path, parent)) {
                unique.push(path);
            }
        }
        unique
    }

    fn excluded(&self, path: &Path) -> bool {
        within(path, &self.excluded)
            || path.file_name().is_some_and(|leaf| {
                self.private_files.iter().any(|file| {
                    file.file_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case(leaf))
                        && same_path(path, file)
                })
            })
    }

    fn maintain(&self) -> Result<(), String> {
        let mut db = Store::open(&self.database)?;
        let stop = Arc::clone(&self.shared);
        let sender = self.commands.clone();
        let mut watcher = notify::recommended_watcher(move |value: notify::Result<Event>| {
            if stop.stopped.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(event) = value {
                if matches!(event.kind, EventKind::Access(_)) {
                    return;
                }
                if !event.need_rescan() && sender.try_send(Work::Changed(event)).is_ok() {
                    return;
                }
            }
            stop.overflow.store(true, Ordering::Release);
        })
        .ok();
        let mut roots = self.roots();
        let mut slots = BTreeMap::new();
        for stale in db.roots()? {
            if !roots.iter().any(|p| same_path(p, &stale)) {
                let _ = db.drop_root(&stale)?;
            }
        }
        for root in &roots {
            self.attach(root, &mut watcher, &mut slots);
        }
        self.reconcile_roots(&mut db, &roots, false)?;
        let mut next_topology = Instant::now() + WATCH_RETRY;
        while !self.stop() {
            if self.shared.force.swap(false, Ordering::AcqRel) {
                self.reconcile_roots(&mut db, &roots, true)?;
            }
            if self.shared.overflow.swap(false, Ordering::AcqRel) {
                self.reconcile_roots(&mut db, &roots, false)?;
            }
            let mut batch = Vec::new();
            if let Ok(Work::Changed(event)) = self.events.recv_timeout(Duration::from_millis(180)) {
                let mut rename = matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
                batch.push(event);
                let start = Instant::now();
                let hard_limit = start + Duration::from_millis(30);
                let mut quiet = start + Duration::from_millis(if rename { 17 } else { 9 });
                while !self.stop() {
                    let Some(remaining) =
                        quiet.min(hard_limit).checked_duration_since(Instant::now())
                    else {
                        break;
                    };
                    match self.events.recv_timeout(remaining) {
                        Ok(Work::Changed(event)) => {
                            rename |= matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
                            batch.push(event);
                            quiet =
                                Instant::now() + Duration::from_millis(if rename { 17 } else { 9 });
                        }
                        Ok(Work::Wake) | Err(_) => break,
                    }
                    if batch.len() >= 2048 {
                        break;
                    }
                }
            }
            if !batch.is_empty() && !self.stop() {
                if let Err(error) = self.incremental(&mut db, &roots, batch) {
                    self.set_state(|s| s.error = Some(error));
                    self.reconcile_roots(&mut db, &roots, false)?;
                }
            }
            let now = Instant::now();
            if now >= next_topology && !self.stop() {
                next_topology = now + WATCH_RETRY;
                let current = self.roots();
                for removed in roots
                    .iter()
                    .filter(|r| !current.iter().any(|p| same_path(p, r)))
                {
                    if let Some(watcher) = watcher.as_mut() {
                        let _ = watcher.unwatch(removed);
                    }
                    slots.remove(removed);
                    db.drop_root(removed)?;
                }
                let mut dirty = Vec::new();
                for root in &current {
                    if !slots.contains_key(root) {
                        self.attach(root, &mut watcher, &mut slots);
                        dirty.push(root.clone());
                    }
                    let Some(slot) = slots.get(root) else {
                        continue;
                    };
                    if !slot.attached && now >= slot.retry {
                        let prior = slot.fallback;
                        self.attach(root, &mut watcher, &mut slots);
                        let retried = slots.get_mut(root).expect("a watch slot was added");
                        if retried.attached || now >= prior {
                            dirty.push(root.clone());
                        } else {
                            retried.fallback = prior;
                        }
                    }
                }
                roots = current;
                if !dirty.is_empty() {
                    self.reconcile_roots(&mut db, &dirty, false)?;
                }
                self.progress(&db);
            }
        }
        Ok(())
    }

    fn attach(
        &self,
        root: &Path,
        watcher: &mut Option<RecommendedWatcher>,
        slots: &mut BTreeMap<PathBuf, Watch>,
    ) {
        let attached = watcher
            .as_mut()
            .is_some_and(|w| w.watch(root, RecursiveMode::Recursive).is_ok());
        let now = Instant::now();
        slots.insert(
            root.to_owned(),
            Watch {
                attached,
                retry: now + WATCH_RETRY,
                fallback: now + FALLBACK_INTERVAL,
            },
        );
    }

    fn set_state(&self, edit: impl FnOnce(&mut State)) {
        if let Ok(mut state) = self.shared.state.lock() {
            edit(&mut state);
        }
    }

    fn progress(&self, db: &Store) {
        if let Ok((count, version)) = db.progress() {
            self.set_state(|s| {
                s.count = count;
                s.version = version;
            });
        }
    }

    fn reconcile_roots(
        &self,
        db: &mut Store,
        roots: &[PathBuf],
        force: bool,
    ) -> Result<(), String> {
        self.set_state(|s| {
            s.building = true;
            s.journal_roots = 0;
            s.skipped = 0;
            s.error = None;
        });
        self.progress(db);
        for root in roots {
            if self.stop() {
                break;
            }
            let volume = Journal::open(root);
            let start = volume.as_ref().and_then(Journal::checkpoint);
            if !force {
                if let (Some(volume), Some(end)) = (&volume, &start) {
                    let saved = db
                        .checkpoint(root)?
                        .and_then(|value| serde_json::from_str::<Checkpoint>(&value).ok());
                    if let Some(prior) = saved {
                        if let Some(plan) = volume.plan(&prior, end, &self.shared.stopped) {
                            if self.apply_journal(db, root, plan).is_ok()
                                && volume.checkpoint().is_some_and(|check| {
                                    check.journal_id == end.journal_id
                                        && check.next_usn >= end.next_usn
                                })
                            {
                                let token =
                                    serde_json::to_string(end).map_err(|e| e.to_string())?;
                                db.set_checkpoint(root, Some(&token))?;
                                self.set_state(|s| s.journal_roots += 1);
                                self.progress(db);
                                continue;
                            }
                        }
                    }
                }
            }
            let generation = db.begin_scan(root)?;
            let complete = self.walk(db, root, root, generation)?;
            if complete && !self.stop() {
                db.finish_scan(root, generation)?;
                let token = start
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()
                    .map_err(|e| e.to_string())?;
                db.set_checkpoint(root, token.as_deref())?;
            }
            self.progress(db);
        }
        self.set_state(|s| s.building = false);
        Ok(())
    }

    fn walk(
        &self,
        db: &mut Store,
        root: &Path,
        start: &Path,
        generation: i64,
    ) -> Result<bool, String> {
        let mut queue = VecDeque::from([start.to_owned()]);
        let mut collection = Vec::new();
        let mut records = 0usize;
        let mut complete = true;
        let mut last = Instant::now();
        while let Some(dir) = queue.pop_front() {
            if self.stop() {
                return Ok(false);
            }
            match scan::directory(&dir, &|p| self.excluded(p), &self.shared.stopped) {
                Ok(Some(entries)) => {
                    for entry in &entries {
                        if entry.attributes & (scan::DIRECTORY | scan::REPARSE) == scan::DIRECTORY {
                            queue.push_back(PathBuf::from(&entry.path));
                        }
                    }
                    records += entries.len();
                    collection.push(DirSnapshot { dir, entries });
                }
                Ok(None) => {
                    if same_path(&dir, start) {
                        complete = false;
                    }
                }
                Err(error) => {
                    if self.stop() {
                        return Ok(false);
                    }
                    if !matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
                    ) || same_path(&dir, start)
                    {
                        complete = false;
                    }
                    if error.kind() != io::ErrorKind::NotFound {
                        self.set_state(|s| s.skipped = s.skipped.saturating_add(1));
                    }
                }
            }
            if !collection.is_empty()
                && (records >= BATCH_FILES
                    || collection.len() >= BATCH_DIRS
                    || last.elapsed() >= Duration::from_millis(180))
            {
                db.apply_snapshots(root, generation, &collection)?;
                collection.clear();
                records = 0;
                last = Instant::now();
                self.progress(db);
            }
        }
        if !collection.is_empty() {
            db.apply_snapshots(root, generation, &collection)?;
        }
        Ok(complete)
    }

    fn apply_journal(
        &self,
        db: &mut Store,
        root: &Path,
        plan: usn::ReplayPlan,
    ) -> Result<(), String> {
        for path in plan.reparse {
            if within(&path, root) && !same_path(&path, root) && !self.excluded(&path) {
                db.purge_descendants(root, &path)?;
            }
        }
        let mut snapshots = Vec::new();
        for path in plan.directories {
            if !within(&path, root) || self.excluded(&path) {
                continue;
            }
            if !scan::reachable(&path, root) {
                return Err(t(
                    "需要重新核对变化的目录。",
                    "The changed folder needs to be rescanned.",
                )
                .into());
            }
            let snapshot = scan::directory(&path, &|p| self.excluded(p), &self.shared.stopped)
                .map_err(|e| e.to_string())?
                .ok_or(t(
                    "变化目录已不可读取。",
                    "The changed folder can no longer be read.",
                ))?;
            snapshots.push(DirSnapshot {
                dir: path,
                entries: snapshot,
            });
            if snapshots.len() >= 32 {
                db.apply_snapshots(root, 0, &snapshots)?;
                snapshots.clear();
            }
        }
        if !snapshots.is_empty() {
            db.apply_snapshots(root, 0, &snapshots)?;
        }
        for subtree in plan.subtrees {
            if !within(&subtree, root) || self.excluded(&subtree) {
                continue;
            }
            if !scan::reachable(&subtree, root) {
                return Err(t(
                    "需要重新核对变化的子树。",
                    "The changed folder tree needs to be rescanned.",
                )
                .into());
            }
            db.purge_descendants(root, &subtree)?;
            if !self.walk(db, root, &subtree, 0)? {
                return Err(t(
                    "变化子树需要完整核对。",
                    "The changed folder tree needs a full scan.",
                )
                .into());
            }
        }
        let mut links = Vec::new();
        for change in plan.links {
            if !within(&change.path, root) || self.excluded(&change.path) {
                continue;
            }
            let mut item = scan::item(&change.path)
                .map_err(|e| e.to_string())?
                .ok_or(t(
                    "硬链接在回补时发生变化。",
                    "A hard link changed while the journal was being applied.",
                ))?;
            item.size = Some(change.size);
            item.modified = change.modified_unix_ms;
            item.attributes = change.attributes;
            links.push(FileChange {
                path: change.path,
                entry: Some(item),
            });
        }
        if !links.is_empty() {
            db.reconcile(root, &[], &links)?;
        }
        if self.stop() {
            return Err(t("索引已停止。", "Indexing stopped.").into());
        }
        Ok(())
    }

    fn incremental(
        &self,
        db: &mut Store,
        roots: &[PathBuf],
        events: Vec<Event>,
    ) -> Result<(), String> {
        let mut changed: BTreeMap<PathBuf, BTreeSet<PathBuf>> = BTreeMap::new();
        let mut rename_fragments = BTreeMap::<String, u8>::new();
        for event in events {
            let fragment = match event.kind {
                EventKind::Modify(ModifyKind::Name(RenameMode::From)) => 1,
                EventKind::Modify(ModifyKind::Name(RenameMode::To)) => 2,
                _ => 0,
            };
            for path in event.paths {
                let path = PathBuf::from(crate::clean_path(&path));
                if self.excluded(&path) {
                    continue;
                }
                if let Some(root) = roots.iter().find(|r| within(&path, r)) {
                    if same_path(&path, root) {
                        self.shared.overflow.store(true, Ordering::Release);
                    } else {
                        if fragment != 0 {
                            if let Some(parent) = path.parent() {
                                *rename_fragments.entry(path_key(parent)).or_default() |= fragment;
                            }
                        }
                        changed.entry(root.clone()).or_default().insert(path);
                    }
                }
            }
        }
        for (root, paths) in changed {
            if self.stop() {
                break;
            }
            let mut parents = BTreeMap::<PathBuf, Vec<PathBuf>>::new();
            for path in paths {
                if let Some(parent) = path.parent() {
                    parents.entry(parent.to_owned()).or_default().push(path);
                }
            }
            let mut snapshots = Vec::new();
            let mut changes = Vec::new();
            let mut subtrees = BTreeSet::new();
            for (parent, paths) in parents {
                if self.stop() {
                    return Ok(());
                }
                if !scan::reachable(&parent, &root) {
                    self.shared.overflow.store(true, Ordering::Release);
                    continue;
                }
                let mut names = BTreeSet::new();
                let incomplete_rename = rename_fragments
                    .get(&path_key(&parent))
                    .is_some_and(|bits| *bits != 3);
                let case_change =
                    incomplete_rename || paths.iter().any(|path| !names.insert(path_key(path)));
                let indexed_parent = db.contains_directory(&root, &parent)?;
                if case_change || !indexed_parent {
                    if let Some(entries) =
                        scan::directory(&parent, &|p| self.excluded(p), &self.shared.stopped)
                            .map_err(|e| e.to_string())?
                    {
                        snapshots.push(DirSnapshot {
                            dir: parent.clone(),
                            entries,
                        });
                    }
                }
                for path in paths {
                    let entry = scan::item(&path).map_err(|e| e.to_string())?;
                    if entry.as_ref().is_some_and(|e| {
                        e.attributes & (scan::DIRECTORY | scan::REPARSE) == scan::DIRECTORY
                    }) && (case_change || !db.contains_directory(&root, &path)?)
                    {
                        subtrees.insert(path.clone());
                    }
                    if !case_change && indexed_parent {
                        changes.push(FileChange { path, entry });
                    }
                }
            }
            db.reconcile(&root, &snapshots, &changes)?;
            for subtree in subtrees {
                if scan::reachable(&subtree, &root) && !self.walk(db, &root, &subtree, 0)? {
                    self.shared.overflow.store(true, Ordering::Release);
                }
            }
        }
        self.progress(db);
        Ok(())
    }
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

pub(super) fn within(path: &Path, root: &Path) -> bool {
    // Scope checks compare components, so C:\\Data2 never matches C:\\Data.
    let mut candidate = path.components();
    for expected in root.components() {
        let Some(actual) = candidate.next() else {
            return false;
        };
        let (a, b) = (actual.as_os_str(), expected.as_os_str());
        if a == b || a.eq_ignore_ascii_case(b) {
            continue;
        }
        if ordinal_upper(&a.to_string_lossy()) != ordinal_upper(&b.to_string_lossy()) {
            return false;
        }
    }
    true
}

fn path_key(path: &Path) -> String {
    ordinal_upper(path.to_string_lossy().trim_end_matches(['\\', '/']))
}

pub(super) fn ordinal_upper(value: &str) -> String {
    if value.is_ascii() {
        return value.to_ascii_uppercase();
    }
    value
        .chars()
        .map(|ch| {
            let mut upper = ch.to_uppercase();
            let first = upper.next().unwrap_or(ch);
            // Windows ordinal path comparison never expands one character into
            // several. Folding ß onto SS here could merge different directories.
            if upper.next().is_none() { first } else { ch }
        })
        .collect()
}

fn private_files(path: &Path) -> Vec<PathBuf> {
    let mut paths = vec![path.to_owned(), path.with_extension("owner")];
    for extension in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(extension);
        paths.push(PathBuf::from(name));
    }
    paths
}

pub fn serve(args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut args = args;
    let mut roots = Vec::new();
    let mut database = None;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--index-root" => {
                let path = args
                    .next()
                    .ok_or(t("缺少索引目录。", "Specify a folder to index."))?;
                let root = fs::canonicalize(path).map_err(|e| e.to_string())?;
                if !root.is_dir() {
                    return Err(t(
                        "索引范围必须是文件夹。",
                        "The indexing scope must be a folder.",
                    )
                    .into());
                }
                roots.push(PathBuf::from(crate::clean_path(&root)));
            }
            "--index-db" | "--db" => {
                let path = PathBuf::from(args.next().ok_or(t(
                    "缺少索引数据库路径。",
                    "Specify the index database path.",
                ))?);
                if !path.is_absolute() || path.file_name().is_none() {
                    return Err(t(
                        "索引数据库需要完整路径。",
                        "The index database requires an absolute path.",
                    )
                    .into());
                }
                database = Some(path);
            }
            _ => return Err(t("未知索引进程参数。", "Unknown indexing argument.").into()),
        }
    }
    let profile = crate::get_profile();
    let database = database.unwrap_or_else(|| {
        let keys = roots
            .iter()
            .map(|path| crate::clean_path(path))
            .collect::<Vec<_>>();
        crate::index_database(&keys)
    });
    let service = IndexService::new(database, roots, profile);
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut output = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        let response = serde_json::from_str::<Value>(&line)
            .map_err(|e| e.to_string())
            .and_then(|request| service.request(&request))
            .unwrap_or_else(|error| json!({"items":[],"hasMore":false,"count":null,"error":error}));
        writeln!(output, "{response}").map_err(|e| e.to_string())?;
        output.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}
