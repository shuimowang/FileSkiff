use crate::i18n::t;
pub(crate) mod calendar;
mod coverage;
mod prefetch;
mod priority;
use coverage::Coverage;
mod phonetic;
mod scan;
mod store;
mod usn;

use crate::files::Entry;
use notify::{
    Event, EventKind, RecursiveMode, Watcher,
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

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum MatchMode {
    #[default]
    Literal,
    Pinyin,
}

// The default keeps the fast posting order. Sort only when explicitly
// requested; always break ties with the immutable row id in SQL.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
enum ResultOrder {
    Name,
    Size,
    Modified,
    Type,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Request {
    order: Option<ResultOrder>,
    descending: bool,
    match_mode: MatchMode,
    fuzzy_fallback: bool,
    action: Option<String>,
    query: String,
    #[serde(deserialize_with = "Filters::checked")]
    filters: Filters,
    offset: usize,
    limit: Option<usize>,
    show_hidden: bool,
    show_protected: bool,
    include_count: bool,
    // Restricts this query, never the persisted index or the background worker.
    scope: Option<PathBuf>,
    scopes: Option<Vec<PathBuf>>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    File,
    Folder,
}

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Filters {
    kind: Option<Kind>,
    // A query-time union of Windows drive letters, independent of the
    // persisted index roots (which may be subdirectories or UNC paths).
    drives: Vec<String>,
    extensions: Vec<String>,
    // Dotted suffixes from file choosers, e.g. ".tar.gz". Apply these
    // before counting and paging, never to just the first result batch.
    file_suffixes: Vec<String>,
    min_bytes: Option<u64>,
    max_bytes: Option<u64>,
    modified_from: Option<i64>,
    modified_before: Option<i64>,
    exclude_words: Vec<String>,
}

impl Filters {
    fn checked<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let mut filters = Self::deserialize(input)?;
        // Validate even while the index is being created. Never silently drop
        // malformed constraints and return a broader search.
        let mut remaining = 4096usize;
        let mut valid = |s: &str| {
            let n = s.encode_utf16().count();
            if n == 0 || n > 255 || n > remaining || s.chars().any(char::is_control) {
                return false;
            }
            remaining -= n;
            true
        };
        if filters.drives.len() > 26
            || filters.drives.iter().any(
                |drive| !matches!(drive.as_bytes(), [letter, b':'] if letter.is_ascii_alphabetic()),
            )
            || filters.extensions.len() > 256
            || filters.file_suffixes.len() > 256
            || filters.file_suffixes.iter().any(|item| {
                !valid(item)
                    || !item.starts_with('.')
                    || item[1..]
                        .split('.')
                        .any(|part| part.is_empty() || part != part.trim())
                    || item.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', ';'])
            })
            || filters.exclude_words.len() > 32
            || filters.extensions.iter().any(|ext| {
                !valid(ext)
                    || ext.trim() != ext
                    || ext.contains(['.', '/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            })
            || filters
                .exclude_words
                .iter()
                .any(|word| !valid(word) || word.trim().is_empty())
        {
            return Err(serde::de::Error::custom("invalid filters"));
        }
        for drive in &mut filters.drives {
            drive.make_ascii_uppercase();
        }
        filters.drives.sort_unstable();
        filters.drives.dedup();
        for ext in &mut filters.extensions {
            *ext = ordinal_upper(ext);
        }
        for suffix in &mut filters.file_suffixes {
            *suffix = suffix.to_lowercase();
        }
        Ok(filters)
    }
}

// Pinned searches are data, not a general index command channel. Fail closed
// on an unknown field or a missing filter instead of widening the query.
pub(crate) fn valid_desktop_query(value: &Value) -> bool {
    if !value.as_object().is_some_and(|o| {
        o.keys().all(|key| {
            matches!(
                key.as_str(),
                "query"
                    | "showHidden"
                    | "showProtected"
                    | "matchMode"
                    | "filters"
                    | "order"
                    | "descending"
                    | "scope"
            )
        })
    }) {
        return false;
    }
    let Ok(q) = serde_json::from_value::<Request>(value.clone()) else {
        return false;
    };
    q.query.encode_utf16().count() <= 4096
        && !q.query.contains('\0')
        && q.scope.as_ref().is_none_or(|path| path.is_absolute())
        && (!q.query.trim().is_empty() || q.filters != Filters::default())
}

struct Retry {
    scope: Option<PathBuf>,
    drives: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Auto,
    Serial,
    Parallel,
    Enhanced,
}

impl Mode {
    fn effective(self, scoped: bool) -> Self {
        match self {
            Self::Auto if !scoped && crate::enhanced::enabled() => Self::Enhanced,
            // Read-ahead won the real fixed-disk benchmark without a service.
            // Separate/small test roots stay conservative, as do low-core PCs.
            Self::Auto
                if !scoped && std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4) =>
            {
                Self::Parallel
            }
            Self::Auto => Self::Serial,
            mode => mode,
        }
    }
}

#[derive(Default)]
struct Technique {
    parallel: bool,
    records: u64,
    guided: usize,
    code: u32,
    setup_ms: u64,
}

impl Technique {
    fn info(&self, root: &Path, journal: bool) -> Value {
        let method = if journal {
            "journal"
        } else if !self.parallel {
            "standard"
        } else if self.guided > 0 {
            "mft"
        } else {
            "parallel"
        };
        json!({"drive":root.to_string_lossy().trim_end_matches('\\'),"method":method,
            "records":self.records,"guided":self.guided,"code":self.code,"setupMs":self.setup_ms})
    }
}

struct State {
    enhanced: Value,
    retry: Option<Retry>,
    count: u64,
    version: u64,
    building: bool,
    passive: bool,
    coverage: coverage::Snapshot,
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
            coverage: coverage::Snapshot::new(),
            retry: None,
            enhanced: Value::Null,
            journal_roots: 0,
            error: None,
        }
    }
}

struct Shared {
    request_pinyin: AtomicBool,
    stopped: AtomicBool,
    force: AtomicBool,
    state: Mutex<State>,
}

pub struct IndexService {
    _foreground: Option<std::os::windows::io::OwnedHandle>,
    database: PathBuf,
    scopes: Vec<PathBuf>,
    reader: Mutex<Option<Store>>,
    shared: Arc<Shared>,
    commands: SyncSender<()>,
    worker: Option<JoinHandle<()>>,
}

impl IndexService {
    // A desktop pin shares the writer lease with the main windows. Sampling
    // this stamp never scans files, opens a DB reader or requests a count.
    pub(crate) fn desktop_stamp(&self) -> (u64, u64, bool, Option<String>) {
        let state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        (
            state.version,
            state.count,
            state.building,
            state.error.clone(),
        )
    }
    pub fn new(database: PathBuf, scopes: Vec<PathBuf>, excluded: PathBuf) -> Self {
        Self::with_mode(database, scopes, excluded, Mode::Auto)
    }

    fn with_mode(database: PathBuf, scopes: Vec<PathBuf>, excluded: PathBuf, mode: Mode) -> Self {
        Self::start(database, scopes, excluded, mode, None)
    }
    pub(crate) fn foreground_open(database: &Path) -> bool {
        priority::active(database)
    }
    pub(crate) fn for_desktop(
        database: PathBuf,
        scopes: Vec<PathBuf>,
        excluded: PathBuf,
        read_only: bool,
    ) -> Self {
        Self::start(database, scopes, excluded, Mode::Auto, Some(read_only))
    }
    fn start(
        database: PathBuf,
        scopes: Vec<PathBuf>,
        excluded: PathBuf,
        mode: Mode,
        desktop: Option<bool>,
    ) -> Self {
        let foreground = if desktop.is_none() {
            priority::announce(&database)
        } else {
            None
        };
        let (send, receive) = mpsc::sync_channel(1);
        let shared = Arc::new(Shared {
            request_pinyin: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            force: AtomicBool::new(false),
            state: Mutex::new(State::default()),
        });
        let start = Worker {
            passive_only: desktop == Some(true),
            mode,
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
        if let Err(error) = &worker
            && let Ok(mut state) = shared.state.lock()
        {
            state.building = false;
            state.error = Some(crate::i18n::fmt!(
                "无法启动本机索引：{error}",
                "Could not start the local index: {error}"; error
            ));
        }
        Self {
            _foreground: foreground,
            database,
            scopes,
            reader: Mutex::new(None),
            shared,
            commands: send,
            worker: worker.ok(),
        }
    }

    pub fn request(&self, args: &Value) -> Result<Value, String> {
        self.request_while(args, None)
    }
    pub(crate) fn request_while(
        &self,
        args: &Value,
        cancelled: Option<Arc<AtomicBool>>,
    ) -> Result<Value, String> {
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
        if action == "retrySkipped" {
            if let Ok(mut state) = self.shared.state.lock()
                && !state.building
                && !state.passive
            {
                state.retry = Some(Retry {
                    scope: request.scope.clone(),
                    drives: request.filters.drives,
                });
                state.building = true;
                let _ = self.commands.try_send(());
            }
            return self.status(request.scope.as_deref(), Vec::new(), false, None);
        }
        if action == "rebuild" {
            self.shared.force.store(true, Ordering::Release);
            if let Ok(mut state) = self.shared.state.lock() {
                state.building = true;
            }
            let _ = self.commands.try_send(());
            return self.status(request.scope.as_deref(), Vec::new(), false, None);
        }
        if action == "status" {
            return self.status(request.scope.as_deref(), Vec::new(), false, None);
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
        if query.is_empty() && request.filters == Filters::default() {
            return self.status(
                request.scope.as_deref(),
                Vec::new(),
                false,
                request.include_count.then_some(0),
            );
        }
        let pinyin = request.match_mode == MatchMode::Pinyin;
        if pinyin && !self.shared.request_pinyin.swap(true, Ordering::AcqRel) {
            let _ = self.commands.try_send(());
        }
        let mut channel = self.reader.lock().map_err(|_| {
            t(
                "本机索引读取正忙。",
                "The local index is busy. Try again in a moment.",
            )
        })?;
        // Stamp the native poller with the version *before* its read.
        // An update committed while the query runs must trigger a follow-up.
        let observed = cancelled
            .as_ref()
            .and_then(|_| self.shared.state.lock().ok().map(|s| s.version));
        if channel.is_none() {
            if !self.database.is_file() {
                return self.status(
                    request.scope.as_deref(),
                    Vec::new(),
                    false,
                    request.include_count.then_some(0),
                );
            }
            match Store::reader(&self.database) {
                Ok(reader) => *channel = Some(reader),
                Err(error) => {
                    let (building, passive) = self
                        .shared
                        .state
                        .lock()
                        .map(|s| (s.building, s.passive))
                        .unwrap_or_default();
                    if building {
                        return self.status(
                            request.scope.as_deref(),
                            Vec::new(),
                            false,
                            request.include_count.then_some(0),
                        );
                    }
                    // Another process may hold the writer lease but still be
                    // creating the schema. Backoff happens off the reader lock.
                    if passive && cancelled.is_some() {
                        let mut status =
                            self.status(request.scope.as_deref(), Vec::new(), false, None)?;
                        status["readerError"] = error.into();
                        return Ok(status);
                    }
                    return Err(error);
                }
            }
        }
        let database = channel.as_ref().expect("reader was opened");
        // A reader belongs to one request until the mutex guard drops.
        // Never interrupt another pane's search or the writer.
        let page = if let Some(cancelled) = cancelled {
            database.search_while(&request, limit, cancelled)?
        } else {
            database.search_request(&request, limit)?
        };
        let mut response = self.status(
            request.scope.as_deref(),
            page.items,
            page.has_more,
            page.count,
        )?;
        if let Some(v) = observed {
            response["version"] = v.into();
        }
        response["scopeCovered"] = page.scope_covered.into();
        response["canSuggest"] = page.can_suggest.into();
        if pinyin && (!database.has_pinyin()? || database.spellings_pending()?) {
            response["preparingMatch"] = true.into();
            response["building"] = true.into();
        }
        if !page.matches.kinds.is_empty() || page.matches.partial {
            response["matchKinds"] = json!(page.matches.kinds);
            response["suggestion"] = page.matches.suggestion.into();
            response["limited"] = page.matches.partial.into();
        }
        Ok(response)
    }

    fn status(
        &self,
        scope: Option<&Path>,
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
        if let Some(error) = &state.error {
            label.push_str(&format!(" · {error}"));
        }
        let (count_indexed, building, passive, version, journals, coverage) = (
            state.count,
            state.building,
            state.passive,
            state.version,
            state.journal_roots,
            state.coverage.clone(),
        );
        let enhanced = state.enhanced.clone();
        drop(state);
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
            json!({"items":items,"hasMore":has_more,"count":count,"status":label,"version":version,
            "indexedCount":count_indexed,"building":building,"passive":passive,"journalRoots":journals,
            "coverage":coverage::describe(&coverage,scope),"enhanced":enhanced,"error":null}),
        )
    }
}

impl IndexService {
    pub(crate) fn request_stop(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        let _ = self.commands.try_send(());
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        self.request_stop();
        // Filesystem calls may block on offline devices. Do not wait on the UI
        // thread; SQLite commits and checkpoints define the restart boundary.
        if let Some(worker) = self.worker.take()
            && worker.is_finished()
        {
            let _ = worker.join();
        }
    }
}

struct Worker {
    passive_only: bool,
    mode: Mode,
    database: PathBuf,
    private_files: Vec<PathBuf>,
    scopes: Vec<PathBuf>,
    excluded: PathBuf,
    shared: Arc<Shared>,
    events: Receiver<()>,
    commands: SyncSender<()>,
}

// The channel only wakes the worker. Queue paths, not notifications: a hot
// file can be written thousands of times during one directory scan. Each
// drive has its own budget and loss marker so one drive cannot starve another.
const MAX_PENDING: usize = 4096;
const RENAME_FROM: u8 = 1;
const RENAME_TO: u8 = 2;
const REPLACED: u8 = 4;
const RECOVERY_DELAY: Duration = Duration::from_secs(3);
const SCAN_COOLDOWN: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Pending {
    paths: BTreeMap<PathBuf, u8>,
    lost: bool,
}

#[derive(Default)]
struct Inbox(BTreeMap<PathBuf, Pending>);

impl Inbox {
    fn push(&mut self, event: notify::Result<Event>, excluded: &Path, private: &[PathBuf]) -> bool {
        let (paths, fragment, lost) = match event {
            Ok(ev) => {
                let lost = ev.need_rescan();
                let fragment = match ev.kind {
                    EventKind::Access(_) if !lost => return false,
                    EventKind::Modify(ModifyKind::Name(RenameMode::From)) => RENAME_FROM,
                    EventKind::Modify(ModifyKind::Name(RenameMode::To)) => RENAME_TO,
                    EventKind::Create(_) | EventKind::Remove(_) => REPLACED,
                    _ => 0,
                };
                (ev.paths, fragment, lost)
            }
            Err(e) => (e.paths, 0, true),
        };
        if paths.is_empty() {
            for pending in self.0.values_mut() {
                pending.lost = true;
            }
            return true;
        }
        let mut wake = false;
        for raw in paths {
            let representable = raw.to_str().is_some();
            let path = PathBuf::from(crate::clean_path(&raw));
            if !lost && ignored(&path, excluded, private) {
                continue;
            }
            let Some((root, queue)) = self.0.iter_mut().find(|(root, _)| within(&path, root))
            else {
                // A backend can report only a device, or an unqualified path,
                // for a lost-event notification.
                if lost {
                    for pending in self.0.values_mut() {
                        pending.lost = true;
                    }
                    wake = true;
                }
                continue;
            };
            wake |= !queue.lost && queue.paths.is_empty();
            if lost || same_path(&path, root) || !representable {
                queue.lost = true;
            } else if let Some(bits) = queue.paths.get_mut(&path) {
                *bits |= fragment;
            } else if queue.paths.len() < MAX_PENDING {
                queue.paths.insert(path, fragment);
            } else {
                queue.lost = true;
            }
        }
        wake
    }
}

fn ignored(path: &Path, excluded: &Path, private: &[PathBuf]) -> bool {
    within(path, excluded)
        || path.file_name().is_some_and(|leaf| {
            private.iter().any(|file| {
                file.file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(leaf))
                    && same_path(path, file)
            })
        })
}

struct Walk {
    prefetch: Option<prefetch::Queue>,
    queue: VecDeque<PathBuf>,
    complete: bool,
    generation: i64,
    checkpoint: Option<String>,
}

impl Walk {
    fn active(&self) -> bool {
        self.prefetch
            .as_ref()
            .map_or_else(|| !self.queue.is_empty(), prefetch::Queue::ready_for_more)
    }
    fn new(start: &Path, generation: i64, checkpoint: Option<String>) -> Self {
        Self {
            prefetch: None,
            queue: VecDeque::from([start.to_owned()]),
            complete: true,
            generation,
            checkpoint,
        }
    }
}

struct Watch {
    technique: Technique,
    attached: bool,
    retry: Instant,
    fallback: Instant,
    pending: bool,
    force: bool,
    earliest: Instant,
    backoff: Duration,
    scan: Option<Walk>,
    journal: bool,
    coverage: Coverage,
    error: Option<String>,
}

impl Watch {
    fn new(now: Instant) -> Self {
        Self {
            attached: false,
            technique: Technique::default(),
            retry: now,
            fallback: now + FALLBACK_INTERVAL,
            pending: true,
            force: false,
            earliest: now,
            backoff: SCAN_COOLDOWN,
            scan: None,
            journal: false,
            coverage: Coverage::default(),
            error: None,
        }
    }

    // Delaying the first repair is enough. Do not postpone it forever on
    // a busy drive, and never clear a lost-event marker without a repair.
    fn schedule(&mut self, now: Instant) {
        if !self.pending {
            self.pending = true;
            self.earliest = self.earliest.max(now + RECOVERY_DELAY);
        }
    }

    fn defer(&mut self, now: Instant) {
        self.scan = None;
        self.pending = true;
        self.earliest = now + self.backoff;
        self.backoff = (self.backoff * 2).min(FALLBACK_INTERVAL);
    }

    fn finished(&mut self, now: Instant, full: bool) {
        self.scan = None;
        self.earliest = if self.force {
            now
        } else {
            now + if full { SCAN_COOLDOWN } else { RECOVERY_DELAY }
        };
        self.backoff = SCAN_COOLDOWN;
        self.journal = !full;
        self.error = None;
    }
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
                    // A queued notification cannot bypass the retry delay.
                    let until = Instant::now() + WATCH_RETRY;
                    while !self.stop() && Instant::now() < until {
                        let _ = self
                            .events
                            .recv_timeout(until.saturating_duration_since(Instant::now()));
                    }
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
        let mut next_read = Instant::now();
        let mut last_stamp = None;
        while !self.stop() {
            if !self.passive_only && handle.try_lock().is_ok() {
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
                if Instant::now() >= next_read {
                    next_read = Instant::now() + WATCH_RETRY;
                    if let Ok(stamp) = reader.coverage_stamp()
                        && Some(stamp) != last_stamp
                        && let Ok(roots) = reader.roots()
                    {
                        let coverage = roots
                            .into_iter()
                            .filter_map(|root| {
                                Coverage::read(&reader, &root).map(|data| (root, data))
                            })
                            .collect();
                        self.set_state(|s| s.coverage = coverage);
                        last_stamp = Some(stamp);
                    }
                }
                // Another window owns the directory watcher. Serialize any
                // requested upgrade in SQLite, never launch a second scan.
                if self.shared.request_pinyin.load(Ordering::Acquire)
                    && reader.has_pinyin() == Ok(false)
                {
                    match Store::open(&self.database).and_then(|mut db| db.enable_pinyin()) {
                        Ok(()) => {}
                        Err(e) => self.set_state(|state| state.error = Some(e)),
                    }
                }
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
        ignored(path, &self.excluded, &self.private_files)
    }

    fn maintain(&self) -> Result<(), String> {
        let mut db = Store::open(&self.database)?;
        let mut pinyin = db.has_pinyin()?;
        let mut spelling = pinyin && db.spellings_pending()?;
        let mut span_backfill = db.spans_pending()?;
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let callback = Arc::clone(&inbox);
        let stop = Arc::clone(&self.shared);
        let sender = self.commands.clone();
        let excluded = self.excluded.clone();
        let private = self.private_files.clone();
        let mut watcher = notify::recommended_watcher(move |value: notify::Result<Event>| {
            if !stop.stopped.load(Ordering::Acquire)
                && callback
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(value, &excluded, &private)
            {
                let _ = sender.try_send(());
            }
        })
        .ok();
        let mut slots = BTreeMap::<PathBuf, Watch>::new();
        let mut mode = self.mode.effective(!self.scopes.is_empty());
        let mut next_topology = Instant::now();
        let mut first = true;
        self.progress(&db);
        while !self.stop() {
            let now = Instant::now();
            if now >= next_topology {
                next_topology = now + WATCH_RETRY;
                pinyin = db.has_pinyin()?;
                let roots = self.roots();
                for stale in db.roots()? {
                    if self.stop() {
                        return Ok(());
                    }
                    if !roots.iter().any(|r| same_path(&stale, r)) {
                        db.drop_root(&stale)?;
                    }
                }
                slots.retain(|path, _| {
                    if roots.contains(path) {
                        return true;
                    }
                    if let Some(w) = watcher.as_mut() {
                        let _ = w.unwatch(path);
                    }
                    inbox
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                        .remove(path);
                    false
                });
                for root in roots {
                    if self.stop() {
                        return Ok(());
                    }
                    let slot = slots.entry(root.clone()).or_insert_with(|| {
                        inbox
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .0
                            .entry(root.clone())
                            .or_default();
                        Watch::new(now)
                    });
                    if !slot.attached && now >= slot.retry {
                        slot.attached = watcher
                            .as_mut()
                            .is_some_and(|w| w.watch(&root, RecursiveMode::Recursive).is_ok());
                        slot.retry = now + WATCH_RETRY;
                        if slot.attached || now >= slot.fallback {
                            // A reattached watcher missed changes from the
                            // start of any in-progress scan until attachment.
                            slot.schedule(now);
                            slot.fallback = now + FALLBACK_INTERVAL;
                        }
                    }
                }
                self.progress(&db);
            }
            if self.shared.force.swap(false, Ordering::AcqRel) {
                mode = self.mode.effective(!self.scopes.is_empty());
                for slot in slots.values_mut() {
                    slot.pending = true;
                    slot.force = true;
                    slot.earliest = now;
                }
            }
            // Keep a short coalescing window for a split rename pair.
            // Between full-scan slices the scan itself already provides it.
            if !first
                && !spelling
                && !slots
                    .values()
                    .any(|s| s.scan.is_some() || (s.force && now >= s.earliest))
                && self.events.recv_timeout(Duration::from_millis(180)).is_ok()
                && !self.stop()
                && !self.shared.force.load(Ordering::Acquire)
            {
                thread::sleep(Duration::from_millis(17));
            }
            first = false;
            let retry = self
                .shared
                .state
                .lock()
                .ok()
                .and_then(|mut s| s.retry.take());
            let mut building = false;
            for (root, slot) in &mut slots {
                if self.stop() {
                    return Ok(());
                }
                if slot.scan.is_none() && slot.pending && Instant::now() >= slot.earliest {
                    slot.pending = false;
                    self.set_state(|s| s.building = true);
                    match self.begin_root(&mut db, root, slot.force, &mut slot.coverage) {
                        Ok(Some(mut pass)) => {
                            slot.technique = Technique::default();
                            if mode != Mode::Serial {
                                let start = Instant::now();
                                let hints = if mode == Mode::Enhanced {
                                    match crate::enhanced::hints(root) {
                                        Ok((table, records)) => {
                                            slot.technique.records = records;
                                            Some(table)
                                        }
                                        Err(code) => {
                                            slot.technique.code = code;
                                            None
                                        }
                                    }
                                } else {
                                    None
                                };
                                slot.technique.setup_ms = start.elapsed().as_millis() as u64;
                                if let Ok(q) = prefetch::Queue::start(
                                    root,
                                    &self.excluded,
                                    &self.private_files,
                                    hints,
                                ) {
                                    slot.technique.parallel = true;
                                    pass.prefetch = Some(q);
                                    pass.queue.clear();
                                }
                            }
                            slot.scan = Some(pass);
                            slot.journal = false;
                            slot.force = false;
                        }
                        Ok(None) => slot.finished(Instant::now(), false),
                        Err(e) => {
                            slot.error = Some(e);
                            slot.defer(Instant::now());
                        }
                    }
                }
                if let Some(pass) = slot.scan.as_mut() {
                    let result = self.walk_batch(&mut db, root, pass, &mut slot.coverage);
                    if let Some(q) = &pass.prefetch {
                        slot.technique.guided = q.guided;
                    }
                    match result {
                        Ok(()) if pass.active() => {
                            building = true;
                            continue;
                        }
                        Ok(()) if !pass.complete => slot.defer(Instant::now()),
                        Ok(()) if !self.stop() => {
                            let result = db
                                .finish_scan(root, pass.generation)
                                .and_then(|_| db.set_checkpoint(root, pass.checkpoint.as_deref()));
                            match result {
                                Ok(()) => slot.finished(Instant::now(), true),
                                Err(e) => {
                                    slot.error = Some(e);
                                    slot.defer(Instant::now());
                                }
                            }
                        }
                        Ok(()) => return Ok(()),
                        Err(e) => {
                            slot.error = Some(e);
                            slot.defer(Instant::now());
                        }
                    }
                }
                if self.stop() {
                    return Ok(());
                }
                // Consume queued changes after the full pass, never before its
                // generation sweep. New events arrive in a fresh buffer.
                let changes = {
                    let mut queue = inbox.lock().unwrap_or_else(|e| e.into_inner());
                    std::mem::take(queue.0.get_mut(root).expect("live watch"))
                };
                if changes.lost {
                    slot.schedule(Instant::now());
                }
                if !changes.paths.is_empty() {
                    match self.incremental(&mut db, root, changes.paths, &mut slot.coverage) {
                        Ok(true) => {}
                        Ok(false) => slot.schedule(Instant::now()),
                        Err(e) => {
                            slot.error = Some(e);
                            slot.schedule(Instant::now());
                        }
                    }
                }
                if !self.stop() && slot.error.is_none() && (!slot.pending || retry.is_some()) {
                    // Deferred sharing conflicts only revisit the affected subtree.
                    let folders = slot.coverage.retries(Instant::now(), retry.as_ref());
                    for folder in folders {
                        if self.stop() {
                            return Ok(());
                        }
                        if !self.retry_branch(&mut db, root, &folder, &mut slot.coverage)? {
                            slot.schedule(Instant::now());
                        }
                    }
                    if !slot.pending {
                        slot.coverage.save(&mut db, root)?;
                    }
                }
            }
            if !self.stop() && !pinyin && self.shared.request_pinyin.load(Ordering::Acquire) {
                db.enable_pinyin()?;
                pinyin = true;
            }
            if !self.stop() && pinyin && (spelling || db.spellings_pending()?) {
                spelling = db.advance_spellings()?;
            }
            if span_backfill && !building && !spelling && !self.stop() {
                span_backfill = db.advance_spans()?;
            }
            self.progress(&db);
            self.set_state(|s| {
                s.building = s.retry.is_some()
                    || building
                    || spelling
                    || self.shared.force.load(Ordering::Acquire);
                s.error = slots.values().find_map(|watch| watch.error.clone());
                s.coverage = slots
                    .iter()
                    .map(|(r, w)| (r.clone(), w.coverage.clone()))
                    .collect();
                s.journal_roots = slots.values().filter(|watch| watch.journal).count();
                let volumes:Vec<_>=slots.iter().map(|(path,w)|w.technique.info(path,w.journal)).collect();
                let active=volumes.iter().any(|v|v["method"]=="mft");
                let parallel=active || volumes.iter().any(|v|v["method"]=="parallel");
                s.enhanced=json!({"requested":mode==Mode::Enhanced,"active":active,"parallel":parallel,
                    "method":if active{"mft"}else if parallel{"parallel"}else if s.journal_roots>0{"journal"}else{"standard"},"volumes":volumes});
            });
        }
        Ok(())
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

    fn begin_root(
        &self,
        db: &mut Store,
        root: &Path,
        force: bool,
        coverage: &mut Coverage,
    ) -> Result<Option<Walk>, String> {
        let volume = Journal::open(root);
        let start = volume.as_ref().and_then(Journal::checkpoint);
        if !force && let (Some(volume), Some(end)) = (&volume, &start) {
            let saved = db
                .checkpoint(root)?
                .and_then(|value| serde_json::from_str::<Checkpoint>(&value).ok());
            if let Some(prior) = saved
                && let Some(plan) = volume.plan(&prior, end, &self.shared.stopped)
            {
                let prior = Coverage::read(db, root);
                let legacy = prior.is_none();
                *coverage = prior.unwrap_or_else(Coverage::new_scan);
                if self.apply_journal(db, root, plan, coverage).is_ok()
                    && (!legacy || self.check_gaps(db, root, coverage).is_ok())
                    && volume.checkpoint().is_some_and(|check| {
                        check.journal_id == end.journal_id && check.next_usn >= end.next_usn
                    })
                {
                    let token = serde_json::to_string(end).map_err(|e| e.to_string())?;
                    coverage.save(db, root)?;
                    db.set_checkpoint(root, Some(&token))?;
                    self.progress(db);
                    return Ok(None);
                }
            }
        }

        if self.stop() {
            return Ok(None);
        }
        let generation = db.begin_scan(root)?;
        *coverage = Coverage::new_scan();
        let checkpoint = start
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| e.to_string())?;
        Ok(Some(Walk::new(root, generation, checkpoint)))
    }

    // Older databases contain a folder row even when enumerating that folder
    // failed. Only inspect these gaps once, after a successful journal replay.
    fn check_gaps(
        &self,
        db: &mut Store,
        root: &Path,
        coverage: &mut Coverage,
    ) -> Result<(), String> {
        for dir in db.missing_directories(root, &self.shared.stopped)? {
            if self.stop() || !self.retry_branch(db, root, &dir, coverage)? {
                return Err(t(
                    "需要重新核对变化的目录。",
                    "The changed folder needs to be rescanned.",
                )
                .into());
            }
        }
        Ok(())
    }

    fn retry_branch(
        &self,
        db: &mut Store,
        root: &Path,
        dir: &Path,
        coverage: &mut Coverage,
    ) -> Result<bool, String> {
        // Never open a path supplied by a caller. Validate even a cached issue
        // against this root, its current parent listing and junctions.
        if !within(dir, root)
            || self.excluded(dir)
            || same_path(dir, root)
            || !dir.is_absolute()
            || dir
                .components()
                .any(|p| matches!(p, std::path::Component::ParentDir))
        {
            return Ok(true);
        }
        if !db.contains_item(root, dir)? {
            coverage.forget_tree(dir);
            return Ok(true);
        }
        let Some(parent) = dir.parent() else {
            return Ok(false);
        };
        if !scan::reachable(parent, root) {
            return Ok(false);
        }
        self.walk(db, root, dir, coverage)
    }

    fn changed_directory(
        &self,
        db: &mut Store,
        root: &Path,
        dir: &Path,
        coverage: &mut Coverage,
    ) -> Result<Option<Vec<Entry>>, String> {
        match scan::directory(dir, &|p| self.excluded(p), &self.shared.stopped) {
            Ok(Some(entries)) => {
                coverage.success(dir);
                coverage.reconcile(dir, &entries);
                Ok(Some(entries))
            }
            Err(e)
                if !same_path(dir, root)
                    && (coverage::busy(&e) || e.kind() == io::ErrorKind::PermissionDenied) =>
            {
                if !coverage::busy(&e) {
                    db.purge_descendants(root, dir)?;
                }
                coverage.record(dir, &e);
                Ok(None)
            }
            Err(e) => Err(e.to_string()),
            Ok(None) => Err(t(
                "需要重新核对变化的目录。",
                "The changed folder needs to be rescanned.",
            )
            .into()),
        }
    }

    fn walk(
        &self,
        db: &mut Store,
        root: &Path,
        start: &Path,
        coverage: &mut Coverage,
    ) -> Result<bool, String> {
        let mut pass = Walk::new(start, 0, None);
        while pass.active() && !self.stop() {
            self.walk_batch(db, root, &mut pass, coverage)?;
        }
        Ok(pass.complete && !self.stop())
    }

    // One bounded BFS slice per root per turn. Inaccessible directories
    // count against the time budget too, even when no snapshot was built.
    fn walk_batch(
        &self,
        db: &mut Store,
        root: &Path,
        pass: &mut Walk,
        coverage: &mut Coverage,
    ) -> Result<(), String> {
        let mut records = 0;
        let mut collection = Vec::new();
        let started = Instant::now();
        let parallel = pass.prefetch.is_some();
        while pass.active() {
            if self.stop() {
                return Ok(());
            }
            let (dir, listing) = if let Some(q) = pass.prefetch.as_mut() {
                let Some(result) = q.next(&self.shared.stopped).map_err(|e| e.to_string())? else {
                    return Ok(());
                };
                result
            } else {
                let Some(dir) = pass.queue.pop_front() else {
                    break;
                };
                let result = scan::directory(&dir, &|p| self.excluded(p), &self.shared.stopped);
                (dir, result)
            };
            match listing {
                Ok(Some(entries)) => {
                    if pass.generation == 0 {
                        coverage.success(&dir);
                        coverage.reconcile(&dir, &entries);
                    }
                    if !parallel {
                        for entry in &entries {
                            if entry.attributes & (scan::DIRECTORY | scan::REPARSE)
                                == scan::DIRECTORY
                            {
                                pass.queue.push_back(PathBuf::from(&entry.path));
                            }
                        }
                    }
                    records += entries.len();
                    collection.push(DirSnapshot { dir, entries });
                }
                Ok(None) => {
                    coverage.forget_tree(&dir);
                    if same_path(&dir, root) {
                        pass.complete = false;
                    } else if pass.generation == 0 {
                        db.purge_descendants(root, &dir)?;
                    }
                }
                Err(error) => {
                    if self.stop() {
                        return Ok(());
                    }
                    coverage.record(&dir, &error);
                    if same_path(&dir, root) {
                        pass.complete = false;
                    } else if coverage::busy(&error) {
                        if pass.generation != 0 {
                            db.retain_branch(root, &dir, pass.generation)?;
                        }
                    } else if error.kind() == io::ErrorKind::PermissionDenied {
                        // The generation sweep removes now-inaccessible descendants.
                        // A partial walk does not have a sweep of its own.
                        if pass.generation == 0 {
                            db.purge_descendants(root, &dir)?;
                        }
                    } else if error.kind() != io::ErrorKind::NotFound {
                        pass.complete = false;
                    } else if pass.generation == 0 {
                        db.purge_descendants(root, &dir)?;
                    }
                }
            }

            // Amortize SQLite/FTS commits, with the same time-slice bound.
            if records >= BATCH_FILES * if parallel { 2 } else { 1 }
                || collection.len() >= BATCH_DIRS * if parallel { 4 } else { 1 }
                || started.elapsed() >= Duration::from_millis(180)
            {
                break;
            }
        }
        if !collection.is_empty() && !self.stop() {
            db.apply_snapshots(root, pass.generation, &collection)?;
            self.progress(db);
        }
        Ok(())
    }

    fn apply_journal(
        &self,
        db: &mut Store,
        root: &Path,
        plan: usn::ReplayPlan,
        coverage: &mut Coverage,
    ) -> Result<(), String> {
        for path in plan.reparse {
            if self.stop() {
                return Err(t("索引已停止。", "Indexing stopped.").into());
            }
            if within(&path, root) && !same_path(&path, root) && !self.excluded(&path) {
                db.purge_descendants(root, &path)?;
                coverage.forget_tree(&path);
            }
        }
        let mut snapshots = Vec::new();
        for path in plan.directories {
            if self.stop() {
                return Err(t("索引已停止。", "Indexing stopped.").into());
            }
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
            let Some(snapshot) = self.changed_directory(db, root, &path, coverage)? else {
                continue;
            };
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
            if self.stop() {
                return Err(t("索引已停止。", "Indexing stopped.").into());
            }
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
            // Parent snapshots already reconcile removed or renamed children.
            // Keep prior listings until we have the replacement listing.
            if !self.walk(db, root, &subtree, coverage)? {
                return Err(t(
                    "变化子树需要完整核对。",
                    "The changed folder tree needs a full scan.",
                )
                .into());
            }
        }
        let mut links = Vec::new();
        for change in plan.links {
            if self.stop() {
                return Err(t("索引已停止。", "Indexing stopped.").into());
            }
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
        root: &Path,
        events: BTreeMap<PathBuf, u8>,
        coverage: &mut Coverage,
    ) -> Result<bool, String> {
        let mut complete = true;
        let mut parents = BTreeMap::<PathBuf, (BTreeMap<PathBuf, u8>, u8)>::new();
        for (path, fragment) in events {
            if let Some(parent) = path.parent() {
                let group = parents.entry(parent.to_owned()).or_default();
                group.0.insert(path, fragment);
                group.1 |= fragment & (RENAME_FROM | RENAME_TO);
            }
        }
        let mut snapshots = Vec::new();
        let mut changes = Vec::new();
        let mut subtrees = BTreeSet::new();
        let mut repaired = BTreeSet::new();
        for (parent, (paths, fragments)) in parents {
            if self.stop() {
                return Ok(false);
            }
            // An event below a previously unreadable folder cannot establish
            // that its contents are now enumerable. Recheck from that boundary.
            if let Some(blocked) = coverage.boundary(&parent) {
                if repaired.insert(blocked.clone())
                    && !self.retry_branch(db, root, &blocked, coverage)?
                {
                    complete = false;
                }
                continue;
            }
            // Transient directories often vanish before a burst is consumed.
            // Relist their nearest accessible ancestor, not the entire volume.
            if !scan::reachable(&parent, root) {
                let found = parent
                    .ancestors()
                    .skip(1)
                    .take_while(|p| within(p, root))
                    .find(|p| scan::reachable(p, root));
                if let Some(folder) = found {
                    if repaired.insert(folder.to_owned())
                        && let Some(entries) = self.changed_directory(db, root, folder, coverage)?
                    {
                        snapshots.push(DirSnapshot {
                            dir: folder.to_owned(),
                            entries,
                        });
                    }
                } else {
                    complete = false;
                }
                continue;
            }
            let names = paths.keys().map(|p| path_key(p)).collect::<BTreeSet<_>>();
            let case_change =
                matches!(fragments, RENAME_FROM | RENAME_TO) || names.len() != paths.len();
            let new_parent = !db.contains_directory(root, &parent)?;
            let mut relist = case_change || new_parent;
            let before = changes.len();
            for (path, flags) in &paths {
                if self.stop() {
                    return Ok(false);
                }
                let Ok(entry) = scan::item(path) else {
                    // An individual file may deny opening but still be
                    // visible in its parent's directory enumeration.
                    relist = true;
                    break;
                };
                if entry.as_ref().is_none_or(|e| {
                    e.attributes & (scan::DIRECTORY | scan::REPARSE) != scan::DIRECTORY
                }) && (entry.is_none() || entry.as_ref().is_some_and(|e| e.is_dir))
                {
                    coverage.forget_tree(path);
                }
                if !relist && entry.is_none() && !db.contains_item(root, path)? {
                    relist = true;
                    break;
                }
                if entry.as_ref().is_some_and(|e| {
                    e.attributes & (scan::DIRECTORY | scan::REPARSE) == scan::DIRECTORY
                }) && (*flags != 0 || !db.contains_directory(root, path)?)
                {
                    subtrees.insert(path.clone());
                }
                if !relist {
                    changes.push(FileChange {
                        path: path.clone(),
                        entry,
                    });
                }
            }
            if relist {
                changes.truncate(before);
                if let Some(entries) = self.changed_directory(db, root, &parent, coverage)? {
                    // A locked file must not make us walk every unrelated
                    // or access-restricted sibling on a system drive.
                    for entry in &entries {
                        if entry.attributes & (scan::DIRECTORY | scan::REPARSE) != scan::DIRECTORY {
                            continue;
                        }
                        let path = Path::new(&entry.path);
                        if (new_parent || names.contains(&path_key(path)))
                            && (case_change
                                || paths.get(path).is_some_and(|bits| *bits != 0)
                                || !db.contains_directory(root, path)?)
                        {
                            subtrees.insert(path.to_owned());
                        }
                    }
                    snapshots.push(DirSnapshot {
                        dir: parent,
                        entries,
                    });
                }
            }
        }
        if self.stop() {
            return Ok(false);
        }
        // A vanished subdirectory and its child can be reported together.
        // Its parent's snapshot already accounts for the deletion. Applying
        // that exact delete a second time would invalidate the entire batch.
        if !snapshots.is_empty() && !changes.is_empty() {
            let authoritative: BTreeSet<_> = snapshots.iter().map(|s| path_key(&s.dir)).collect();
            changes.retain(|c| {
                !c.path
                    .parent()
                    .is_some_and(|p| authoritative.contains(&path_key(p)))
            });
        }
        db.reconcile(root, &snapshots, &changes)?;
        for subtree in subtrees {
            if self.stop() {
                return Ok(false);
            }
            if !scan::reachable(&subtree, root) || !self.walk(db, root, &subtree, coverage)? {
                complete = false;
            }
        }
        Ok(complete)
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
    let mut mode = Mode::Auto;
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--index-mode" if mode == Mode::Auto => {
                mode = match args.next().as_deref() {
                    Some("serial") => Mode::Serial,
                    Some("standard") => Mode::Parallel,
                    Some("parallel") => Mode::Parallel,
                    Some("enhanced") => Mode::Enhanced,
                    _ => return Err(t("未知索引进程参数。", "Unknown indexing argument.").into()),
                }
            }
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
    let service = IndexService::with_mode(database, roots, profile, mode);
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

#[cfg(test)]
mod maintenance_tests {
    use super::*;
    use notify::event::{CreateKind, Flag, RemoveKind};
    use tempfile::tempdir;

    #[test]
    fn own_io_is_filtered_before_queue_and_overflow_is_per_drive() {
        let mut inbox = Inbox::default();
        let c = PathBuf::from(r"C:\");
        let d = PathBuf::from(r"D:\");
        inbox.0.insert(c.clone(), Pending::default());
        inbox.0.insert(d.clone(), Pending::default());
        let hidden = c.join("profile");
        let internal = private_files(&c.join("db").join("files.db"));
        let event = |path| Ok(Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path));
        for i in 0..MAX_PENDING + 100 {
            assert!(!inbox.push(
                event(hidden.join(format!("WebView/Cache/{i}"))),
                &hidden,
                &internal
            ));
            assert!(!inbox.push(
                event(internal[i % internal.len()].clone()),
                &hidden,
                &internal
            ));
        }
        assert!(inbox.0[&c].paths.is_empty() && !inbox.0[&c].lost);
        for _ in 0..MAX_PENDING + 100 {
            inbox.push(event(c.join("hot.log")), &hidden, &internal);
        }
        assert_eq!(inbox.0[&c].paths.len(), 1);
        assert!(!inbox.0[&c].lost);
        for i in 0..MAX_PENDING {
            inbox.push(event(c.join(i.to_string())), &hidden, &internal);
        }
        assert!(inbox.0[&c].lost);
        assert_eq!(inbox.0[&c].paths.len(), MAX_PENDING);
        assert!(inbox.push(event(d.join("kept")), &hidden, &internal));
        assert_eq!(inbox.0[&d].paths.len(), 1);
        assert!(!inbox.0[&d].lost);
        inbox.push(
            Ok(Event::new(EventKind::Any).set_flag(Flag::Rescan)),
            &hidden,
            &internal,
        );
        assert!(inbox.0[&d].lost);
    }

    #[test]
    fn repeated_losses_neither_force_immediate_scans_nor_starve_recovery() {
        let now = Instant::now();
        let mut slot = Watch::new(now);
        slot.pending = false;
        slot.finished(now, true);
        for n in 0..80 {
            slot.schedule(now + Duration::from_secs(n));
        }
        assert!(slot.pending);
        assert_eq!(slot.earliest, now + SCAN_COOLDOWN);
        let mut last = now;
        for delay in [60, 120, 180, 180] {
            slot.defer(last);
            assert_eq!(
                slot.earliest.duration_since(last),
                Duration::from_secs(delay)
            );
            last = slot.earliest;
        }
    }

    #[test]
    fn worker_handles_live_changes_while_a_different_root_is_unavailable() {
        let dir = tempdir().unwrap();
        let root = dir.path().join("test");
        fs::create_dir(&root).unwrap();
        let absent = dir.path().join("absent");
        let profile = root.join("private");
        fs::create_dir(&profile).unwrap();
        let database = root.join("files.db");
        let mut service = IndexService::new(
            database.clone(),
            vec![absent.clone(), root.clone()],
            profile.clone(),
        );
        let wait = |name: &str, expected: usize| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let state = service.request(&json!({"query":name})).unwrap();
                if !state["building"].as_bool().unwrap()
                    && state["items"].as_array().unwrap().len() == expected
                {
                    return;
                }
                assert!(Instant::now() < deadline, "{state}");
                thread::sleep(Duration::from_millis(40));
            }
        };
        wait("created.txt", 0);
        let sub = root.join("short-lived");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("created.txt"), "ok").unwrap();
        wait("created.txt", 1);
        fs::remove_file(sub.join("created.txt")).unwrap();
        fs::remove_dir(&sub).unwrap();
        wait("created.txt", 0);
        for _ in 0..150 {
            fs::write(profile.join("noise.txt"), "noise").unwrap();
        }
        fs::write(root.join("final.txt"), "ok").unwrap();
        wait("final.txt", 1);
        wait("noise.txt", 0);
        let page = service
            .request(&json!({"query":"  ","filters":{"extensions":["TXT"]},"includeCount":true}))
            .unwrap();
        assert_eq!(page["count"], 1);
        assert_eq!(page["items"][0]["name"], "final.txt");
        let empty = service
            .request(&json!({"filters":{},"includeCount":true}))
            .unwrap();
        assert_eq!(empty["count"], 0);
        let store = Store::reader(&database).unwrap();
        assert_eq!(store.indexed_count().unwrap(), 1);
        assert!(store.checkpoint(&absent).unwrap().is_none());
        let worker = service.worker.take().unwrap();
        drop(service);
        let deadline = Instant::now() + Duration::from_secs(4);
        while !worker.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(12));
        }
        assert!(worker.is_finished());
        worker.join().unwrap();
    }

    #[test]
    fn case_rename_and_both_sides_of_a_move_survive_coalescing() {
        let root = PathBuf::from(r"D:\scope");
        let mut inbox = Inbox::default();
        inbox.0.insert(root.clone(), Pending::default());
        let ignore = root.join("private");
        let p = root.join("old");
        let q = root.join("OLD");
        let mut push = |kind, path| inbox.push(Ok(Event::new(kind).add_path(path)), &ignore, &[]);
        push(EventKind::Remove(RemoveKind::Any), p.clone());
        push(
            EventKind::Modify(ModifyKind::Name(RenameMode::From)),
            p.clone(),
        );
        push(
            EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            q.clone(),
        );
        push(EventKind::Create(CreateKind::Any), q.clone());
        assert_eq!(inbox.0[&root].paths[&p], REPLACED | RENAME_FROM);
        assert_eq!(inbox.0[&root].paths[&q], REPLACED | RENAME_TO);
    }
}
