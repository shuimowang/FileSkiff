use crate::i18n::t;
mod action;
mod activity;
mod settings;
mod windows;

pub(crate) const CLIPBOARD_ACTION: &str = "06563728-27be-49ae-27c7-08de9afcb260";

pub(crate) fn is_clipboard_action(id: &str) -> bool {
    use sha2::{Digest, Sha256};
    // A pre-release installation saved its local Quicker alias. Match its
    // fingerprint so the rule still uses Notify: without distributing that
    // machine's ID. This never chooses a target: only the saved ID is invoked.
    const LEGACY_ALIAS: [u8; 32] = [
        0x97, 0xc3, 0x5b, 0xce, 0x49, 0xf7, 0xcb, 0x74, 0x36, 0x21, 0x18, 0xdd, 0x3d, 0x71, 0x69,
        0x35, 0x8b, 0xe9, 0xbd, 0xea, 0x30, 0x34, 0xfc, 0x6a, 0xab, 0x0c, 0xf5, 0x97, 0xac, 0xfc,
        0x61, 0x3f,
    ];
    id.eq_ignore_ascii_case(CLIPBOARD_ACTION)
        || (id.len() == 36 && <[u8; 32]>::from(Sha256::digest(id.as_bytes())) == LEGACY_ALIAS)
}

use notify::{
    Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{ModifyKind, RenameMode},
};
use serde_json::{Value, json};
use settings::Rule;
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PUMP: Duration = Duration::from_millis(275);
const DEDUP: Duration = Duration::from_millis(750);
const RENAME_PAIR: Duration = Duration::from_millis(300);
const RETRY: Duration = Duration::from_secs(15);
const PROBE_INTERVAL: Duration = Duration::from_secs(5);
const MAX_PROBES: usize = 4;
const RECLAIM: Duration = Duration::from_secs(3);
const ACTION_PAUSE: Duration = Duration::from_secs(3);
const MAX_LOG: usize = 500;
const MAX_RAW: usize = 1024;

pub fn config_path(home: &Path, scopes: &[String]) -> PathBuf {
    let root = if scopes.is_empty() {
        home.to_owned()
    } else {
        home.join("Index")
            .join("Scopes")
            .join(crate::scope_key(scopes))
    };
    root.join("folder-monitors.xml")
}

pub(crate) fn enabled(path: &Path) -> bool {
    settings::read(path).is_ok_and(|rules| rules.iter().any(|rule| rule.enabled))
}

// A disabled profile can be viewed and edited without a resident process.
// The profile change mutex serializes windows; the watcher mutex also fences
// older installations. No watcher is ever created by this code path.
pub(crate) fn offline(path: &Path, args: &Value) -> Result<Value, String> {
    let editing = matches!(args["action"].as_str(), Some("save" | "remove"));
    let _guard = if editing {
        let mut lock = windows::Owner::new(path).map_err(|e| e.to_string())?;
        if !lock.acquire().map_err(|e| e.to_string())? {
            return Err(t(
                "监控由另一个青屿窗口管理。",
                "Another FileSkiff window manages folder monitoring.",
            )
            .into());
        }
        Some(lock)
    } else {
        None
    };
    let mut rules = settings::read(path)?;
    if editing {
        if rules.iter().any(|r| r.enabled) {
            return Err(t("文件夹监控已关闭。", "Folder monitoring is off.").into());
        }
        edit(path, &mut rules, args)?;
    }
    let paused = rules.iter().any(|r| r.enabled);
    let rows: Vec<_> = rules
        .iter()
        .map(|r| r.view(t("已暂停", "Paused")))
        .collect();
    Ok(
        json!({"version":0,"rules":rows,"control":!paused,"events":[],"paused":paused,"active":0,"problem":null}),
    )
}

fn edit(path: &Path, rules: &mut Vec<Rule>, args: &Value) -> Result<(), String> {
    let changed = t("所选规则已更新。", "The selected rule has changed.");
    let prior = args["key"]
        .as_str()
        .map(|key| {
            rules
                .iter()
                .position(|rule| rule.key() == key)
                .ok_or(changed)
        })
        .transpose()?;
    // A deleted folder can be watched again under the same key. A widget
    // must never apply an old command to that replacement rule.
    let toggle = args["setEnabledOnly"] == true;
    if (toggle || args.get("expectedRuleId").is_some())
        && prior.is_none_or(|index| args["expectedRuleId"] != rules[index].rule_id)
    {
        return Err(changed.into());
    }
    if toggle {
        let enabled = args["enabled"]
            .as_bool()
            .filter(|_| args["action"] == "save")
            .ok_or(t(
                "监控开关设置无效。",
                "Invalid monitoring switch setting.",
            ))?;
        let rule = &mut rules[prior.ok_or(changed)?];
        if rule.enabled == enabled {
            return Ok(());
        }
        rule.enabled = enabled;
    } else if args["action"] == "remove" {
        rules.remove(prior.ok_or(t("请选择一条监控规则。", "Select a monitoring rule."))?);
    } else {
        let rule = Rule::from_request(args, prior.map(|index| &rules[index]))?;
        if rules.iter().enumerate().any(|(index, item)| {
            Some(index) != prior && settings::same_folder(&item.folder, &rule.folder)
        }) {
            return Err(t(
                "这个文件夹已有监控规则，请编辑原规则。",
                "This folder already has a monitoring rule. Edit the existing rule.",
            )
            .into());
        }
        if let Some(index) = prior {
            rules[index] = rule;
        } else {
            rules.push(rule);
        }
    }
    settings::save(path, rules)
}

pub struct Monitor {
    send: mpsc::Sender<Command>,
    worker: Mutex<Option<JoinHandle<()>>>,
    active: Arc<AtomicUsize>,
}

impl Monitor {
    pub fn active(&self) -> usize {
        self.active.load(Relaxed)
    }
    pub fn new(path: PathBuf, tray: isize) -> Self {
        let active = Arc::new(AtomicUsize::new(0));
        let count = active.clone();
        let (send, requests) = mpsc::channel();
        let commands = send.clone();
        let worker = thread::Builder::new()
            .name("qingyu-folder-monitor".into())
            .spawn(move || Worker::new(path, commands, tray).run(requests, count))
            .ok();
        Self {
            send,
            worker: Mutex::new(worker),
            active,
        }
    }

    pub fn request(&self, args: &Value) -> Result<Value, String> {
        let (send, receive) = mpsc::sync_channel(1);
        self.send
            .send(Command::Request(args.clone(), send))
            .map_err(|_| t("文件夹监控已关闭。", "Folder monitoring is off."))?;
        receive
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| t("监控响应超时。", "The folder monitor timed out."))?
    }

    pub fn shutdown(&self) {
        if let Ok(mut worker) = self.worker.lock()
            && let Some(worker) = worker.take()
        {
            let _ = self.send.send(Command::Stop);
            let _ = worker.join();
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

type WatchRegistration = (RecommendedWatcher, Option<windows::DirectoryIdentity>);

enum Command {
    Request(Value, mpsc::SyncSender<Result<Value, String>>),
    WatchReady(u64, u64, notify::Result<WatchRegistration>),
    ProbeReady(
        u64,
        u64,
        std::io::Result<Option<windows::DirectoryIdentity>>,
    ),
    ActionDone(u64, Result<(), String>),
    Stop,
}

struct RawChange {
    slot: u64,
    generation: u64,
    result: notify::Result<Event>,
    at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChangeType {
    Created = 1,
    Deleted = 2,
    Changed = 4,
    Renamed = 8,
}

impl ChangeType {
    fn name(self) -> &'static str {
        match self {
            Self::Renamed => "Renamed",
            Self::Created => "Created",
            Self::Deleted => "Deleted",
            Self::Changed => "Changed",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Renamed => t("重命名", "Renamed"),
            Self::Created => t("新建", "Created"),
            Self::Deleted => t("删除", "Deleted"),
            Self::Changed => t("修改", "Modified"),
        }
    }
}

#[derive(Clone)]
struct Change {
    kind: ChangeType,
    path: PathBuf,
    old: Option<PathBuf>,
    time: u64,
    iso: String,
}

impl Change {
    fn summary(&self) -> String {
        let name = self
            .path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy();
        format!("{} · {name}", self.kind.label())
    }

    fn new(kind: ChangeType, path: PathBuf, old: Option<PathBuf>) -> Self {
        Self {
            kind,
            path,
            old,
            time: clock_millis(),
            iso: windows::iso_time(),
        }
    }
}

fn clock_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

struct Slot {
    id: u64,
    generation: u64,
    rule: Rule,
    watcher: Option<RecommendedWatcher>,
    connecting: bool,
    identity: Option<windows::DirectoryIdentity>,
    probe_running: bool,
    probe_after: Instant,
    retry_after: Instant,
    reported_failure: bool,
    recent: HashMap<PathBuf, Instant>,
    activity: activity::Activity,
    rename_from: Option<(PathBuf, Instant)>,
    live: Arc<AtomicBool>,
    action_waiting: Vec<Change>,
    action_omitted: usize,
    action_running: bool,
    action_fallback: Option<(usize, String)>,
    action_after: Instant,
}

impl Slot {
    fn new(id: u64, rule: Rule) -> Self {
        Self {
            id,
            generation: 0,
            rule,
            watcher: None,
            connecting: false,
            identity: None,
            probe_running: false,
            probe_after: Instant::now() + PROBE_INTERVAL,
            retry_after: Instant::now(),
            reported_failure: false,
            recent: HashMap::new(),
            activity: activity::Activity::default(),
            rename_from: None,
            live: Arc::new(AtomicBool::new(true)),
            action_waiting: Vec::new(),
            action_omitted: 0,
            action_running: false,
            action_fallback: None,
            action_after: Instant::now(),
        }
    }

    fn state(&self, control: bool, problem: bool) -> &'static str {
        if !self.rule.enabled {
            t("已暂停", "Paused")
        } else if problem {
            t("不可用", "Unavailable")
        } else if !control {
            t("由另一窗口管理", "Managed in another window")
        } else if self.watcher.is_some() {
            t("监控中", "Monitoring")
        } else if self.connecting {
            t("正在连接", "Connecting")
        } else {
            t("连接失败，稍后重试", "Connection failed. Retrying soon")
        }
    }

    fn events(&mut self, event: Event, now: Instant) -> Vec<Change> {
        let mut results = self.expired_rename(now).into_iter().collect::<Vec<_>>();
        let mut paths = event.paths.into_iter();
        match event.kind {
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {
                if let (Some(old), Some(new)) = (paths.next(), paths.next()) {
                    results.push(Change::new(ChangeType::Renamed, new, Some(old)));
                }
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::From)) => {
                if let Some(from) = paths.next()
                    && let Some((previous, _)) = self.rename_from.replace((from, now))
                {
                    results.push(Change::new(ChangeType::Deleted, previous, None));
                }
            }
            EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                if let Some(to) = paths.next() {
                    let old = self.rename_from.take().map(|(path, _)| path);
                    let kind = if old.is_some() {
                        ChangeType::Renamed
                    } else {
                        ChangeType::Created
                    };
                    results.push(Change::new(kind, to, old));
                }
            }
            other => {
                // Windows emits two adjacent events for a rename. Once a different event
                // arrives, do not pair a stale source with the next unrelated destination.
                if let Some((from, _)) = self.rename_from.take() {
                    results.push(Change::new(ChangeType::Deleted, from, None));
                }
                let kind = match other {
                    EventKind::Create(_) => Some(ChangeType::Created),
                    EventKind::Remove(_) => Some(ChangeType::Deleted),
                    EventKind::Modify(ModifyKind::Name(_)) => Some(ChangeType::Renamed),
                    EventKind::Modify(_) => Some(ChangeType::Changed),
                    _ => None,
                };
                if let Some(kind) = kind {
                    results.extend(paths.map(|path| Change::new(kind, path, None)));
                }
            }
        }
        results
    }

    fn expired_rename(&mut self, now: Instant) -> Option<Change> {
        if self
            .rename_from
            .as_ref()
            .is_some_and(|(_, at)| now.duration_since(*at) >= RENAME_PAIR)
        {
            let (from, _) = self.rename_from.take()?;
            return Some(Change::new(ChangeType::Deleted, from, None));
        }
        None
    }

    fn accept(&mut self, item: &Change, now: Instant) -> bool {
        if self.rule.events & item.kind as u8 == 0 {
            return false;
        }
        if item.kind == ChangeType::Changed {
            if self
                .recent
                .get(&item.path)
                .is_some_and(|at| now.duration_since(*at) < DEDUP)
            {
                return false;
            }
            self.recent.insert(item.path.clone(), now);
        } else {
            self.recent.remove(&item.path);
            if let Some(old) = &item.old {
                self.recent.remove(old);
            }
        }
        if self.rule.trigger().is_some() {
            if self.action_waiting.is_empty() && self.rule.clipboard() {
                // A copy often arrives as Create + Write on adjacent watcher ticks.
                // Bound the wait from the first event, even during a continuous copy.
                self.action_after = self.action_after.max(now + Duration::from_millis(350));
            }
            if self.action_waiting.len() < action::MAX_PENDING {
                self.action_waiting.push(item.clone());
            } else {
                self.action_omitted += 1;
            }
        }
        true
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.live.store(false, Relaxed);
    }
}

struct Worker {
    path: PathBuf,
    owner: Option<windows::Owner>,
    problem: Option<String>,
    reclaim_after: Instant,
    opened: bool,
    log: VecDeque<Value>,
    slots: Vec<Slot>,
    next_slot: u64,
    version: u64,
    raw_send: mpsc::SyncSender<RawChange>,
    raw: mpsc::Receiver<RawChange>,
    lost: Arc<AtomicUsize>,
    commands: mpsc::Sender<Command>,
    tray: isize,
    notification_error: bool,
    notifications: (usize, String),
}

impl Worker {
    fn new(path: PathBuf, commands: mpsc::Sender<Command>, tray: isize) -> Self {
        let (raw_send, raw) = mpsc::sync_channel(MAX_RAW);
        Self {
            path,
            owner: None,
            problem: None,
            reclaim_after: Instant::now(),
            opened: false,
            log: VecDeque::new(),
            slots: Vec::new(),
            next_slot: 1,
            version: clock_millis(),
            raw_send,
            raw,
            lost: Arc::new(AtomicUsize::new(0)),
            commands,
            tray,
            notification_error: false,
            notifications: (0, String::new()),
        }
    }

    fn run(mut self, requests: mpsc::Receiver<Command>, active: Arc<AtomicUsize>) {
        if self.path.is_file() {
            self.acquire();
        }
        let mut next = Instant::now() + PUMP;
        loop {
            // With every rule paused or removed there is no work to pump.
            // Sleep until a UI command arrives, while retaining the session log.
            let request = if self.control() && !self.slots.iter().any(|s| s.rule.enabled) {
                requests
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            } else {
                requests.recv_timeout(next.saturating_duration_since(Instant::now()))
            };
            match request {
                Ok(Command::Request(args, response)) => {
                    let _ = response.send(self.request(&args));
                }
                Ok(Command::WatchReady(id, generation, result)) => {
                    self.connected(id, generation, result)
                }
                Ok(Command::ProbeReady(id, generation, result)) => {
                    self.probed(id, generation, result)
                }
                Ok(Command::ActionDone(id, result)) => self.action_done(id, result),
                Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let now = Instant::now();
            if now >= next {
                self.tick(now);
                next = now + PUMP;
            }
            active.store(
                self.slots.iter().filter(|s| s.watcher.is_some()).count(),
                Relaxed,
            );
        }
        self.slots.clear();
        active.store(0, Relaxed);
    }

    fn control(&self) -> bool {
        self.owner.as_ref().is_some_and(|owner| owner.has_control)
    }

    fn acquire(&mut self) {
        self.reclaim_after = Instant::now() + RECLAIM;
        let was_opened = self.opened;
        self.opened = true;
        let result = (|| {
            if self.owner.is_none() {
                self.owner = Some(windows::Owner::new(&self.path)?);
            }
            self.owner
                .as_mut()
                .expect("monitor ownership initialized")
                .acquire()
        })();
        match result {
            Ok(control) if !was_opened || control => match settings::read(&self.path) {
                Ok(rules) => {
                    self.problem = None;
                    self.apply(rules);
                }
                Err(error) => {
                    self.problem = Some(crate::i18n::fmt!(
                        "无法读取监控规则 · {error}",
                        "Could not read monitoring rules · {error}"; error
                    ));
                    self.version += 1;
                }
            },
            Err(error) => {
                let reason = crate::i18n::fmt!(
                    "无法取得文件夹监控权限 · {error}",
                    "Could not acquire control of folder monitoring · {error}"; error
                );
                if self.problem.as_ref() != Some(&reason) {
                    self.problem = Some(reason);
                    self.version += 1;
                }
            }
            _ => {}
        }
    }

    fn apply(&mut self, rules: Vec<Rule>) {
        let previous = std::mem::take(&mut self.slots);
        let mut old: Vec<_> = previous.into_iter().map(Some).collect();
        for rule in rules {
            let reuse = old
                .iter()
                .position(|slot| slot.as_ref().is_some_and(|slot| slot.rule == rule));
            if let Some(slot) = reuse.and_then(|index| old[index].take()) {
                self.slots.push(slot);
            } else {
                self.slots.push(Slot::new(self.next_slot, rule));
                self.next_slot += 1;
            }
        }
        drop(old);
        self.version += 1;
        self.connect(Instant::now());
    }

    fn connect(&mut self, now: Instant) {
        if !self.control() || self.problem.is_some() {
            return;
        }
        for index in 0..self.slots.len() {
            let slot = &mut self.slots[index];
            if !slot.rule.enabled
                || slot.watcher.is_some()
                || slot.connecting
                || now < slot.retry_after
            {
                continue;
            }
            let send = self.raw_send.clone();
            let lost = Arc::clone(&self.lost);
            let reply = self.commands.clone();
            let id = slot.id;
            let generation = slot.generation;
            let folder = slot.rule.folder.clone();
            let mode = if slot.rule.recursive {
                RecursiveMode::Recursive
            } else {
                RecursiveMode::NonRecursive
            };
            slot.connecting = true;
            self.version += 1;
            let opening = thread::Builder::new()
                .name("qingyu-monitor-connect".into())
                .spawn(move || {
                    let opened = (|| {
                        let identity =
                            windows::directory_identity(&folder).map_err(notify::Error::io)?;
                        let mut watcher = notify::recommended_watcher(move |result| {
                            if let Err(mpsc::TrySendError::Full(_)) = send.try_send(RawChange {
                                slot: id,
                                generation,
                                result,
                                at: Instant::now(),
                            }) {
                                lost.fetch_add(1, Relaxed);
                            }
                        })?;
                        watcher.watch(&folder, mode)?;
                        Ok((watcher, identity))
                    })();
                    let _ = reply.send(Command::WatchReady(id, generation, opened));
                });
            if let Err(error) = opening {
                self.failed(index, now, &error.to_string());
            }
        }
    }

    fn connected(&mut self, id: u64, generation: u64, result: notify::Result<WatchRegistration>) {
        let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.id == id && slot.generation == generation)
        else {
            return;
        };
        match result {
            Ok((watcher, identity)) => {
                let slot = &mut self.slots[index];
                slot.watcher = Some(watcher);
                slot.connecting = false;
                slot.identity = identity;
                slot.probe_after = Instant::now() + PROBE_INTERVAL;
                slot.reported_failure = false;
                self.version += 1;
            }
            Err(error) => self.failed(index, Instant::now(), &error.to_string()),
        }
    }

    fn probe(&mut self, now: Instant) {
        // On Windows the notify backend can stop a watch without a callback after
        // a watched directory is removed. Verify the registered directory identity
        // on background jobs so a slow share cannot block the monitor panel.
        let pending = self.slots.iter().filter(|slot| slot.probe_running).count();
        let mut available = MAX_PROBES.saturating_sub(pending);
        for slot in &mut self.slots {
            if available == 0 {
                break;
            }
            if slot.watcher.is_none() || slot.probe_running || slot.probe_after > now {
                continue;
            }
            let folder = slot.rule.folder.clone();
            let (id, generation) = (slot.id, slot.generation);
            let reply = self.commands.clone();
            slot.probe_after = now + PROBE_INTERVAL;
            slot.probe_running = thread::Builder::new()
                .name("qingyu-monitor-check".into())
                .spawn(move || {
                    let result = windows::directory_identity(&folder);
                    let _ = reply.send(Command::ProbeReady(id, generation, result));
                })
                .is_ok();
            available -= usize::from(slot.probe_running);
        }
    }

    fn probed(
        &mut self,
        id: u64,
        generation: u64,
        result: std::io::Result<Option<windows::DirectoryIdentity>>,
    ) {
        let Some(index) = self
            .slots
            .iter()
            .position(|slot| slot.id == id && slot.generation == generation)
        else {
            return;
        };
        let slot = &mut self.slots[index];
        slot.probe_running = false;
        let now = Instant::now();
        match result {
            Err(error) => self.failed(index, now, &error.to_string()),
            Ok(Some(current)) if slot.identity.is_some_and(|prior| prior != current) => {
                self.failed(
                    index,
                    now,
                    t(
                        "监控目录已被替换，正在重新连接。",
                        "The monitored folder was replaced. Reconnecting.",
                    ),
                );
                self.slots[index].retry_after = now;
            }
            Ok(Some(current)) => slot.identity = Some(current),
            Ok(None) => {}
        }
    }

    fn failed(&mut self, index: usize, now: Instant, error: &str) {
        let slot = &mut self.slots[index];
        let was_active = slot.watcher.take().is_some() || slot.connecting;
        slot.connecting = false;
        slot.probe_running = false;
        // Events already queued by a retired watcher must not run actions after reconnection.
        slot.generation += 1;
        slot.rename_from = None;
        slot.activity = activity::Activity::default();
        slot.retry_after = now + RETRY;
        if !slot.reported_failure {
            slot.reported_failure = true;
            self.note(
                Some(index),
                crate::i18n::fmt!(
                    "监控暂不可用，期间可能遗漏变化 · {error}",
                    "Monitoring paused. Some changes may be missed · {error}"; error
                ),
            );
        } else if was_active {
            self.version += 1;
        }
    }

    fn request(&mut self, args: &Value) -> Result<Value, String> {
        if !self.opened {
            self.acquire();
        }
        match args["action"].as_str().unwrap_or("status") {
            "status" => return Ok(self.status(args["version"].as_u64())),
            "clear" => {
                self.log.clear();
                self.version += 1;
                return Ok(self.status(None));
            }
            "save" | "remove" => {}
            _ => return Err(t("未知监控操作。", "Unknown monitoring operation.").into()),
        }
        if !self.control() {
            return Err(self.problem.clone().unwrap_or_else(|| {
                t(
                    "监控由另一个青屿窗口管理。",
                    "Another FileSkiff window manages folder monitoring.",
                )
                .into()
            }));
        }
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        let mut rules: Vec<_> = self.slots.iter().map(|slot| slot.rule.clone()).collect();
        edit(&self.path, &mut rules, args)?;
        self.apply(rules);
        Ok(self.status(None))
    }

    fn status(&self, since: Option<u64>) -> Value {
        if since == Some(self.version) {
            return json!({"version": self.version});
        }
        let control = self.control();
        let has_problem = self.problem.is_some();
        json!({
            "version": self.version,
            "control": control,
            "problem": self.problem,
            "active": self.slots.iter().filter(|slot| slot.watcher.is_some()).count(),
            "rules": self.slots.iter().map(|slot| slot.rule.view(slot.state(control, has_problem))).collect::<Vec<_>>(),
            "events": self.log
        })
    }

    fn tick(&mut self, now: Instant) {
        if !self.opened {
            return;
        }
        if !self.control() && now >= self.reclaim_after {
            self.acquire();
        }
        if !self.control() {
            return;
        }
        self.connect(now);
        self.probe(now);
        for _ in 0..MAX_RAW {
            let Ok(raw) = self.raw.try_recv() else { break };
            let Some(index) = self.slots.iter().position(|slot| {
                slot.id == raw.slot
                    && slot.generation == raw.generation
                    && (slot.watcher.is_some() || slot.connecting)
            }) else {
                continue;
            };
            match raw.result {
                Ok(event) if event.need_rescan() => self.failed(
                    index,
                    now,
                    t(
                        "Windows 通知缓冲区需要重新连接。",
                        "Reconnecting to Windows file notifications.",
                    ),
                ),
                Ok(event) => {
                    let slot = &mut self.slots[index];
                    for change in slot.events(event, raw.at) {
                        self.observe(index, change, now);
                    }
                }
                Err(error) => self.failed(index, now, &error.to_string()),
            }
        }
        let lost = self.lost.swap(0, Relaxed);
        if lost != 0 {
            self.note(
                None,
                crate::i18n::fmt!(
                    "变化过密，监控队列略过 {lost} 条事件。",
                    "Too many changes at once. Events skipped: {lost}."; lost
                ),
            );
        }
        for index in 0..self.slots.len() {
            let slot = &mut self.slots[index];
            let change = slot.expired_rename(now);
            slot.recent.retain(|_, at| now.duration_since(*at) < DEDUP);
            if let Some(change) = change {
                self.observe(index, change, now);
            }
            let slot = &mut self.slots[index];
            for change in slot.activity.ready(now, slot.rule.recursive) {
                self.record(index, change, now);
            }
            self.run_action(index, now);
        }
        self.notify();
    }

    fn observe(&mut self, index: usize, change: Change, now: Instant) {
        let slot = &mut self.slots[index];
        if slot.rule.trigger().is_some() && !slot.rule.clipboard() {
            self.record(index, change, now);
        } else {
            slot.activity.push(change, now, slot.rule.recursive);
        }
    }

    fn record(&mut self, index: usize, change: Change, now: Instant) {
        let slot = &mut self.slots[index];
        if !slot.accept(&change, now) {
            return;
        }
        if slot.rule.sends_notice() && !slot.rule.clipboard() {
            self.notifications.0 += 1;
            if self.notifications.0 == 1 {
                self.notifications.1 = change.summary();
            }
        }
        let entry = json!({
            "ruleId":slot.rule.rule_id,
            "kind":change.kind.name(), "time":change.time, "folder":slot.rule.folder.to_string_lossy(),
            "path":change.path.to_string_lossy(), "oldPath":change.old.as_ref().map(|p|p.to_string_lossy())
        });
        self.push_log(entry);
    }

    fn notify(&mut self) {
        if !self
            .slots
            .iter()
            .any(|slot| slot.rule.enabled && slot.rule.sends_notice())
        {
            self.notifications = Default::default();
            return;
        }
        let (count, leaf) = std::mem::take(&mut self.notifications);
        if count == 0 {
            return;
        }
        let message = if count == 1 {
            leaf
        } else {
            crate::i18n::fmt!(
                "{count} 条文件变化，点击查看记录。",
                "{count} file changes. Click to view the log."; count
            )
        };
        let result = crate::background::notifications::monitor(self.tray, &message);
        match result {
            Ok(()) => self.notification_error = false,
            Err(error) if !self.notification_error => {
                self.notification_error = true;
                self.note(
                    None,
                    crate::i18n::fmt!(
                        "Windows 通知未送达 · {error}",
                        "Windows notification failed · {error}"; error
                    ),
                );
            }
            Err(_) => {}
        }
    }

    fn run_action(&mut self, index: usize, now: Instant) {
        let slot = &mut self.slots[index];
        if slot.action_running || slot.action_after > now || slot.action_waiting.is_empty() {
            return;
        }
        let Some(action) = slot.rule.trigger().map(str::to_owned) else {
            return;
        };
        let folder = slot.rule.folder.clone();
        let id = slot.id;
        let events = std::mem::take(&mut slot.action_waiting);
        let omitted = std::mem::take(&mut slot.action_omitted);
        if slot.rule.sends_notice() && slot.rule.clipboard() {
            slot.action_fallback = Some((events.len() + omitted, events[0].summary()));
        }
        let alive = Arc::clone(&slot.live);
        let done = self.commands.clone();
        slot.action_running = true;
        if let Err(error) = thread::Builder::new()
            .name("qingyu-monitor-action".into())
            .spawn(move || {
                let result = action::run(&action, &folder, &events, omitted, &alive);
                let _ = done.send(Command::ActionDone(id, result));
            })
        {
            self.action_done(id, Err(error.to_string()));
        }
    }

    fn action_done(&mut self, id: u64, result: Result<(), String>) {
        let Some(index) = self.slots.iter().position(|slot| slot.id == id) else {
            return;
        };
        let slot = &mut self.slots[index];
        slot.action_running = false;
        slot.action_after = Instant::now() + ACTION_PAUSE;
        let fallback = slot.action_fallback.take();
        if let Err(error) = result {
            if let Some((count, summary)) = fallback {
                self.notifications.0 += count;
                if self.notifications.0 == 1 {
                    self.notifications.1 = summary;
                }
            }
            self.note(
                Some(index),
                crate::i18n::fmt!(
                    "Quicker 联动未完成 · {error}",
                    "Could not run the Quicker action · {error}"; error
                ),
            );
        }
    }

    fn note(&mut self, index: Option<usize>, text: String) {
        let rule = index.map(|index| &self.slots[index].rule);
        self.push_log(json!({
            "kind":"Status", "time":clock_millis(), "note":text,
            "ruleId":rule.map(|r| &r.rule_id), "folder":rule.map(|r| r.folder.to_string_lossy())
        }));
    }

    fn push_log(&mut self, mut entry: Value) {
        self.version += 1;
        entry["id"] = json!(self.version);
        self.log.push_front(entry);
        self.log.truncate(MAX_LOG);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn clipboard_only_falls_back_to_windows_on_failure_and_keeps_the_log() {
        let (tx, _) = mpsc::channel();
        let mut worker = Worker::new(PathBuf::new(), tx, 0);
        let rule = Rule::from_request(&json!({"folder":r"D:\工作","events":15}), None).unwrap();
        worker.slots.push(Slot::new(1, rule));
        let file = PathBuf::from(r"D:\工作\清单.txt");
        let now = Instant::now();
        let change = Change::new(ChangeType::Created, file.clone(), None);
        let summary = change.summary();
        worker.record(0, change, now);
        assert_eq!(worker.notifications.0, 0);
        assert_eq!(worker.slots[0].action_waiting.len(), 1);
        assert!(worker.slots[0].action_after > now);
        worker.slots[0].action_fallback = Some((1, summary.clone()));
        worker.action_done(1, Ok(()));
        assert_eq!(worker.notifications.0, 0);
        assert!(worker.slots[0].action_fallback.is_none());
        worker.slots[0].action_fallback = Some((1, summary.clone()));
        worker.action_done(1, Err("test".into()));
        assert_eq!(worker.notifications, (1, summary));
        assert_eq!(worker.log[0]["kind"], "Status");
        assert_eq!(worker.log[1]["path"], file.to_string_lossy().as_ref());
        for entry in &worker.log {
            assert_eq!(entry["ruleId"], worker.slots[0].rule.rule_id);
        }
        worker.note(None, "global".into());
        assert_eq!(worker.log[0]["ruleId"], Value::Null);
    }

    #[test]
    fn legacy_id_is_scoped_read_only_and_survives_a_folder_edit() {
        let work = tempfile::tempdir().unwrap();
        let config = config_path(work.path(), &[]);
        let scoped = config_path(work.path(), &[work.path().to_string_lossy().into_owned()]);
        fs::create_dir_all(scoped.parent().unwrap()).unwrap();
        let key = settings::encode_path(&work.path().join("旧 & 归档"));
        let xml =
            format!(r#"<folderMonitors><folder path64="{key}" events="5" /></folderMonitors>"#);
        fs::write(&config, &xml).unwrap();
        fs::write(&scoped, &xml).unwrap();
        let status = json!({"action":"status"});
        let original = offline(&config, &status).unwrap()["rules"][0].clone();
        let id = &original["ruleId"];
        assert_eq!(id.as_str().unwrap().len(), 32);
        assert_eq!(original["key"], key);
        assert_eq!(
            &offline(&config, &status).unwrap()["rules"][0]["ruleId"],
            id
        );
        assert_ne!(
            &offline(&scoped, &status).unwrap()["rules"][0]["ruleId"],
            id
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), xml);
        assert_eq!(fs::read_to_string(&scoped).unwrap(), xml);

        let saved = offline(&config, &json!({
            "action":"save", "key":key, "expectedRuleId":id, "folder":work.path().join("新目录"),
            "enabled":false, "events":3
        })).unwrap();
        assert_ne!(saved["rules"][0]["key"], key);
        assert_eq!(&saved["rules"][0]["ruleId"], id);
        assert_eq!(
            &offline(&config, &status).unwrap()["rules"][0]["ruleId"],
            id
        );
    }

    #[test]
    fn a_recreated_rule_rejects_stale_changes_and_unguarded_toggles() {
        let work = tempfile::tempdir().unwrap();
        let config = config_path(work.path(), &[]);
        let mut create = json!({"action":"save","folder":work.path(),"events":1,"enabled":false});
        let original = offline(&config, &create).unwrap()["rules"][0].clone();
        let remove =
            json!({"action":"remove","key":original["key"],"expectedRuleId":original["ruleId"]});
        offline(&config, &remove).unwrap();
        create["ruleId"] = original["ruleId"].clone();
        let replacement = offline(&config, &create).unwrap()["rules"][0].clone();
        assert_eq!(replacement["key"], original["key"]);
        assert_ne!(replacement["ruleId"], original["ruleId"]);
        let before = fs::read(&config).unwrap();
        assert!(offline(&config, &remove).is_err());
        create["key"] = original["key"].clone();
        create["expectedRuleId"] = original["ruleId"].clone();
        create["enabled"] = true.into();
        assert!(offline(&config, &create).is_err());
        create["setEnabledOnly"] = true.into();
        assert!(offline(&config, &create).is_err());
        create.as_object_mut().unwrap().remove("expectedRuleId");
        assert!(offline(&config, &create).is_err());
        create["expectedRuleId"] = replacement["ruleId"].clone();
        create["enabled"] = "true".into();
        assert!(offline(&config, &create).is_err());
        assert_eq!(fs::read(&config).unwrap(), before);
    }

    #[test]
    fn toggling_changes_only_enabled_even_with_stale_fields() {
        let work = tempfile::tempdir().unwrap();
        let config = config_path(work.path(), &[]);
        let folder = work.path().join("test");
        fs::create_dir(&folder).unwrap();
        let mut rule = Rule::from_request(
            &json!({
                "folder":folder, "events":9, "enabled":false, "quiet":true,
                "notify":true, "recursive":true, "actionId":CLIPBOARD_ACTION
            }),
            None,
        )
        .unwrap();
        settings::save(&config, std::slice::from_ref(&rule)).unwrap();
        let mut toggle = json!({
            "action":"save", "key":rule.key(), "expectedRuleId":rule.rule_id,
            "setEnabledOnly":true, "enabled":true, "folder":work.path().join("stale"),
            "events":1, "quiet":false, "notify":false, "recursive":false, "actionId":""
        });
        let resumed = offline(&config, &toggle).unwrap();
        assert_eq!(resumed["paused"], true);
        rule.enabled = true;
        assert_eq!(settings::read(&config).unwrap(), [rule.clone()]);
        let monitor = Monitor::new(config.clone(), 0);
        toggle["enabled"] = false.into();
        assert_eq!(monitor.request(&toggle).unwrap()["active"], 0);
        monitor.shutdown();
        rule.enabled = false;
        assert_eq!(settings::read(&config).unwrap(), [rule]);
    }

    #[test]
    fn saving_first_rule_offline_and_resuming_does_not_open_a_second_watcher() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("folder-monitors.xml");
        let watched = temp.path().join("inbox");
        fs::create_dir(&watched).unwrap();
        let empty = offline(&config, &json!({"action":"status"})).unwrap();
        assert_eq!(empty["control"], true);
        assert!(!enabled(&config));
        let new =
            json!({"action":"save","folder":watched,"enabled":true,"notify":false,"events":15});
        let saved = offline(&config, &new).unwrap();
        assert_eq!(saved["paused"], true);
        assert!(enabled(&config));
        assert!(offline(&config, &new).is_err());
        let client = Monitor::new(config.clone(), 0);
        let active = wait_for(&client, Duration::from_secs(5), |s| s["active"] == 1);
        let mut args = active["rules"][0].clone();
        args["action"] = json!("save");
        args["enabled"] = json!(false);
        assert_eq!(client.request(&args).unwrap()["active"], 0);
        assert!(!enabled(&config));
        args["enabled"] = json!(true);
        client.request(&args).unwrap();
        wait_for(&client, Duration::from_secs(5), |s| s["active"] == 1);
        assert!(enabled(&config));
        client.shutdown();
        let paused = offline(&config, &json!({"action":"status"})).unwrap();
        assert_eq!(paused["control"], false);
        assert_eq!(paused["rules"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn malformed_offline_rules_are_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("folder-monitors.xml");
        fs::write(&config, "<broken>").unwrap();
        assert!(
            offline(
                &config,
                &json!({"action":"save","folder":temp.path(),"events":1})
            )
            .is_err()
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), "<broken>");
    }

    #[test]
    fn quiet_rule_keeps_events_but_never_queues_a_launch() {
        let dir = tempfile::tempdir().unwrap();
        for action in [CLIPBOARD_ACTION, "25c75893-81c6-4a54-a5fa-486cabbd42ef"] {
            let rule = Rule::from_request(
                &json!({"folder":dir.path(),"events":15,"quiet":true,"actionId":action}),
                None,
            )
            .unwrap();
            let mut slot = Slot::new(1, rule);
            let e = Change::new(ChangeType::Created, dir.path().join("demo.txt"), None);
            assert!(slot.accept(&e, Instant::now()));
            assert!(slot.action_waiting.is_empty() && !slot.rule.sends_notice());
        }
    }
    fn status(monitor: &Monitor) -> Value {
        monitor.request(&json!({"action": "status"})).unwrap()
    }

    fn wait_for(monitor: &Monitor, timeout: Duration, condition: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let current = status(monitor);
            if condition(&current) {
                return current;
            }
            assert!(
                Instant::now() < deadline,
                "monitor condition timed out: {current}"
            );
            thread::sleep(Duration::from_millis(65));
        }
    }

    fn saw(state: &Value, kind: &str, path: &Path) -> bool {
        state["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["kind"] == kind && entry["path"].as_str() == path.to_str())
    }

    #[test]
    fn recursive_monitor_publishes_the_final_copy_not_its_container() {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().join("Downloads");
        let folder = root.join("收件箱");
        fs::create_dir_all(&folder).unwrap();
        let config = fixture.path().join("rules.xml");
        let rule = Rule::from_request(
            &json!({
                "folder": root, "events": 15, "enabled": true, "recursive": true,
                "notify":false, "actionId":""
            }),
            None,
        )
        .unwrap();
        settings::save(&config, &[rule]).unwrap();
        let watch = Monitor::new(config, 0);
        let wait = Duration::from_secs(6);
        wait_for(&watch, wait, |s| s["active"] == 1);
        let partial = folder.join(".fileskiff-0123456789abcdef0123456789abcdef.partial");
        let file = folder.join("示例应用.lnk");
        fs::write(&partial, b"test only").unwrap();
        thread::sleep(PUMP * 4);
        fs::rename(&partial, &file).unwrap();
        wait_for(&watch, wait, |s| saw(s, "Created", &file));
        fs::remove_file(&file).unwrap();
        wait_for(&watch, wait, |s| saw(s, "Deleted", &file));
        thread::sleep(PUMP * 3);
        let log = status(&watch);
        assert!(!saw(&log, "Changed", &folder));
        assert!(!log["events"].to_string().contains(".partial"));
        watch.shutdown();
    }

    #[test]
    fn reconnects_after_watched_directory_is_replaced_at_the_same_path() {
        let fixture = tempfile::tempdir().unwrap();
        let folder = fixture.path().join("重建目录");
        fs::create_dir(&folder).unwrap();
        let original = windows::directory_identity(&folder).unwrap();
        let monitor = Monitor::new(fixture.path().join("monitor.xml"), 0);
        monitor
            .request(&json!({
                "action":"save","folder":folder,"events":1,"enabled":true,"notify":false
            }))
            .unwrap();
        wait_for(&monitor, Duration::from_secs(4), |state| {
            state["active"] == 1
        });

        fs::rename(&folder, fixture.path().join("原目录")).unwrap();
        fs::create_dir(&folder).unwrap();
        let recreated = windows::directory_identity(&folder).unwrap();
        assert_ne!(
            original, recreated,
            "NTFS directory ID changes on replacement"
        );
        wait_for(&monitor, PROBE_INTERVAL + Duration::from_secs(4), |state| {
            state["active"] == 1
                && state["events"].as_array().unwrap().iter().any(|entry| {
                    entry["note"]
                        .as_str()
                        .is_some_and(|note| note.contains("监控目录已被替换"))
                })
        });
        let file = folder.join("重连后新增.txt");
        fs::write(&file, "still watched").unwrap();
        wait_for(&monitor, Duration::from_secs(4), |state| {
            saw(state, "Created", &file)
        });
        monitor.shutdown();
    }

    #[test]
    fn windows_watcher_from_persisted_legacy_rules_survives_panel_and_window_changes() {
        let work = tempfile::tempdir().unwrap();
        let observed = work.path().join("合同 & 归档");
        let sub = observed.join("子文件夹");
        fs::create_dir_all(&sub).unwrap();
        let xml = work.path().join("folder-monitors.xml");
        let old_path = observed.to_string_lossy().replace('&', "&amp;");
        fs::write(&xml, format!(
            "<folderMonitors><folder path=\"{old_path}\" events=\"15\" enabled=\"1\" recursive=\"0\" notify=\"0\" /></folderMonitors>"
        )).unwrap();

        let first = Monitor::new(xml.clone(), 0);
        let second = Monitor::new(xml.clone(), 0);
        let owner = status(&first);
        let other = status(&second);
        let (first, second, active, inactive) = if owner["control"] == true {
            (first, second, owner, other)
        } else {
            (second, first, other, owner)
        };
        let active = if active["active"] == 1 {
            active
        } else {
            wait_for(&first, Duration::from_secs(4), |state| state["active"] == 1)
        };
        assert_eq!(inactive["control"], false);
        assert_eq!(inactive["rules"][0]["state"], "由另一窗口管理");
        let rule = active["rules"][0].clone();
        assert_eq!(rule["ruleId"], inactive["rules"][0]["ruleId"]);
        assert!(!fs::read_to_string(&xml).unwrap().contains("ruleId="));

        let initial = observed.join("报价.txt");
        fs::write(&initial, "报价一").unwrap();
        wait_for(&first, Duration::from_secs(4), |s| {
            saw(s, "Created", &initial)
        });
        thread::sleep(DEDUP + PUMP);
        first.request(&json!({"action":"clear"})).unwrap();
        fs::write(&initial, "报价二").unwrap();
        wait_for(&first, Duration::from_secs(4), |s| {
            saw(s, "Changed", &initial)
        });

        let renamed = observed.join("报价确认.txt");
        fs::rename(&initial, &renamed).unwrap();
        let renamed_event = wait_for(&first, Duration::from_secs(4), |s| {
            saw(s, "Renamed", &renamed)
        });
        assert!(
            renamed_event["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["kind"] == "Renamed"
                    && item["ruleId"] == rule["ruleId"]
                    && item["oldPath"].as_str() == initial.to_str())
        );
        fs::remove_file(&renamed).unwrap();
        wait_for(&first, Duration::from_secs(4), |s| {
            saw(s, "Deleted", &renamed)
        });

        let hidden_child = sub.join("未订阅.txt");
        fs::write(&hidden_child, "测试").unwrap();
        thread::sleep(PUMP * 2);
        assert!(!saw(&status(&first), "Created", &hidden_child));
        let saved = first
            .request(
                &json!({"action":"save", "key":rule["key"], "folder":rule["folder"],
            "events":1, "recursive":true, "enabled":true, "notify":false}),
            )
            .unwrap();
        assert_eq!(saved["rules"][0]["recursive"], true);
        assert_eq!(saved["rules"][0]["ruleId"], rule["ruleId"]);
        wait_for(&first, Duration::from_secs(4), |state| state["active"] == 1);
        let created_child = sub.join("监听到了.txt");
        fs::write(&created_child, "测试").unwrap();
        let created = wait_for(&first, Duration::from_secs(4), |s| {
            saw(s, "Created", &created_child)
        });
        assert!(!saw(&created, "Changed", &created_child));

        first
            .request(
                &json!({"action":"save", "key":rule["key"], "folder":rule["folder"],
            "events":1, "recursive":true, "enabled":false, "notify":false}),
            )
            .unwrap();
        let paused_child = observed.join("暂停期间.txt");
        fs::write(&paused_child, "测试").unwrap();
        thread::sleep(PUMP * 2);
        assert!(!saw(&status(&first), "Created", &paused_child));

        first.shutdown();
        let handed_over = wait_for(&second, Duration::from_secs(5), |s| s["control"] == true);
        assert_eq!(handed_over["rules"][0]["enabled"], false);
        assert_eq!(handed_over["rules"][0]["events"], 1);
        assert_eq!(handed_over["rules"][0]["recursive"], true);
        assert_eq!(handed_over["active"], 0);
        second.shutdown();
        assert!(fs::read_to_string(xml).unwrap().contains("path64="));
    }
}
