//! A comparison belongs to one window. The web UI can select row numbers,
//! but cannot supply new paths to an approved copy operation.
mod scan;
mod sync;

use super::{history, identity, path_key};
use crate::i18n::t;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

const PAGE: usize = 200;
const MAX_SELECTION: usize = 5000;
const MAX_REVIEW: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct Item {
    relative: PathBuf,
    directory: bool,
    size: u64,
    modified: u64,
    change: i64,
    id: identity::Identity,
}

struct Tree {
    root: PathBuf,
    id: identity::Identity,
    dirs: HashMap<String, identity::Identity>,
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
enum Status {
    Left,
    Right,
    Different,
    Same,
    Unverified,
    Time,
    Conflict,
    Blocked,
}

struct Row {
    relative: PathBuf,
    left: Option<Item>,
    right: Option<Item>,
    status: Status,
    reason: String,
}

struct Snapshot {
    left: Tree,
    right: Tree,
    rows: Vec<Row>,
}

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
enum Policy {
    New,
    KeepBoth,
    Update,
}

#[derive(Default)]
struct Progress {
    cancelled: AtomicBool,
    seen: AtomicUsize,
    bytes: AtomicU64,
    current: Mutex<String>,
}
impl Progress {
    fn new() -> Self {
        Self::default()
    }
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release)
    }
    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    fn check(&self) -> Result<(), String> {
        if self.cancelled() {
            Err(t("已取消", "Cancelled").into())
        } else {
            Ok(())
        }
    }
    fn visit(&self, path: &Path) {
        self.seen.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut name) = self.current.try_lock() {
            *name = path.to_string_lossy().into_owned();
        }
    }
    fn bytes(&self, n: u64) {
        self.bytes.fetch_add(n, Ordering::Relaxed);
    }
    fn status(&self) -> Value {
        let name = self.current.lock().unwrap_or_else(|p| p.into_inner());
        json!({"active":true, "processed":self.seen.load(Ordering::Relaxed),
            "bytes":self.bytes.load(Ordering::Relaxed), "current":*name, "cancelled":self.cancelled()})
    }
}

fn stale() -> String {
    t(
        "比较结果已失效，请重新比较。",
        "Comparison expired. Compare the folders again.",
    )
    .into()
}
fn invalid() -> String {
    t(
        "选择中有无法同步的项目，请重新选择。",
        "The selection includes items that cannot be synced. Select again.",
    )
    .into()
}
fn busy() -> String {
    t(
        "请等待文件操作完成。",
        "Wait for file operations to finish.",
    )
    .into()
}
fn limit() -> String {
    t(
        "选择的项目过多，请筛选后分批同步。",
        "Too many items selected. Filter the list and sync in smaller batches.",
    )
    .into()
}
fn token() -> Result<String, String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(format!("{:032x}", u128::from_ne_bytes(b)))
}

#[derive(Clone, Copy)]
struct Direction {
    forward: bool,
    policy: Policy,
}
impl Direction {
    fn parse(args: &Value) -> Result<Self, String> {
        let forward = match args["dir"].as_str() {
            Some("ltr") => true,
            Some("rtl") => false,
            _ => return Err(invalid()),
        };
        let policy = match args["policy"].as_str() {
            Some("new") => Policy::New,
            Some("keepBoth") => Policy::KeepBoth,
            Some("update") => Policy::Update,
            _ => return Err(invalid()),
        };
        Ok(Self { forward, policy })
    }
    fn pair(self, row: &Row) -> Option<(&Item, Option<&Item>)> {
        let (source, dest) = if self.forward {
            (row.left.as_ref()?, row.right.as_ref())
        } else {
            (row.right.as_ref()?, row.left.as_ref())
        };
        match (row.status, dest) {
            (Status::Left, None) if self.forward => Some((source, None)),
            (Status::Right, None) if !self.forward => Some((source, None)),
            (Status::Different, Some(other))
                if self.policy != Policy::New && !source.directory && !other.directory =>
            {
                Some((source, Some(other)))
            }
            _ => None,
        }
    }
    fn roots(self, snapshot: &Snapshot) -> (&Tree, &Tree) {
        if self.forward {
            (&snapshot.left, &snapshot.right)
        } else {
            (&snapshot.right, &snapshot.left)
        }
    }
}

struct Plan {
    token: String,
    direction: Direction,
    ids: Vec<usize>,
}
struct Session {
    token: String,
    snapshot: Snapshot,
}
struct Running {
    job: String,
    progress: Arc<Progress>,
}
#[derive(Default)]
struct State {
    session: Option<Arc<Session>>,
    plan: Option<Plan>,
    active: Option<Running>,
    // A cancellation can overtake a just-queued scan on another worker.
    cancelled: VecDeque<String>,
}
fn state() -> MutexGuard<'static, State> {
    static INSTANCE: OnceLock<Mutex<State>> = OnceLock::new();
    INSTANCE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}
pub(crate) fn cancel_active() {
    if let Some(r) = &state().active {
        r.progress.cancel();
    }
}
fn job_id(args: &Value) -> Result<&str, String> {
    args["job"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 80)
        .ok_or_else(invalid)
}

impl State {
    fn begin(&mut self, job: &str) -> Result<Arc<Progress>, String> {
        if self.active.is_some() {
            return Err(busy());
        }
        if self.cancelled.iter().any(|s| s == job) {
            return Err(t("已取消", "Cancelled").into());
        }
        let progress = Arc::new(Progress::new());
        self.active = Some(Running {
            job: job.to_owned(),
            progress: progress.clone(),
        });
        Ok(progress)
    }
    fn lookup(&self, args: &Value) -> Result<Arc<Session>, String> {
        self.session
            .as_ref()
            .filter(|s| args["session"] == s.token)
            .cloned()
            .ok_or_else(stale)
    }
    fn cancel(&mut self, job: &str) {
        if let Some(run) = self.active.as_ref().filter(|r| r.job == job) {
            run.progress.cancel();
        } else {
            if self.cancelled.len() >= 32 {
                self.cancelled.pop_front();
            }
            self.cancelled.push_back(job.to_owned());
        }
    }
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Different => "different",
            Self::Same => "same",
            Self::Unverified => "unverified",
            Self::Time => "time",
            Self::Blocked => "blocked",
            Self::Conflict => "conflict",
        }
    }
    fn group(self) -> &'static str {
        match self {
            Self::Unverified | Self::Time => "pending",
            Self::Conflict => "blocked",
            _ => self.name(),
        }
    }
}
fn describe(item: &Item) -> Value {
    let millis = (item.modified / 10_000) as i64 - 11_644_473_600_000;
    json!({"size":item.size,"directory":item.directory,"modified":millis})
}
fn describe_row(i: usize, row: &Row, direction: Direction) -> Value {
    json!({"id":i+1, "path":row.relative, "left":row.left.as_ref().map(describe),
        "right":row.right.as_ref().map(describe),"status":row.status.name(),"reason":row.reason,
        "eligible":direction.pair(row).is_some()})
}
fn compare(args: &Value) -> Result<Value, String> {
    let job = job_id(args)?;
    let left = Path::new(crate::text(args, "left")?);
    let right = Path::new(crate::text(args, "right")?);
    let content = crate::flag(args, "content");
    let token = token()?;
    let progress = {
        let mut s = state();
        let progress = s.begin(job)?;
        s.session = None;
        s.plan = None;
        progress
    };
    let result = scan::scan(
        left,
        right,
        content,
        crate::flag(args, "hidden"),
        crate::flag(args, "system"),
        &progress,
    );
    let mut s = state();
    s.active = None;
    progress.check()?;
    let snapshot = result?;
    let mut counts = HashMap::new();
    for row in &snapshot.rows {
        *counts.entry(row.status.group()).or_insert(0usize) += 1;
    }
    let summary = json!({"session":token,"left":snapshot.left.root,"right":snapshot.right.root,
        "content":content,"total":snapshot.rows.len(),"counts":counts,"bytes":progress.bytes.load(Ordering::Relaxed)});
    s.session = Some(Arc::new(Session { token, snapshot }));
    Ok(summary)
}

fn page(args: &Value) -> Result<Value, String> {
    let session = state().lookup(args)?;
    let direction = Direction::parse(args)?;
    let offset = args["offset"].as_u64().unwrap_or_default().min(100000) as usize;
    let query = args["query"].as_str().unwrap_or("").trim();
    if query.len() > 1024 {
        return Err(invalid());
    }
    let query = query.replace('/', "\\").to_lowercase();
    let filter = args["filter"].as_str().unwrap_or("all");
    let mut total = 0;
    let mut eligible = 0;
    let mut ids = Vec::new();
    let mut entries = Vec::with_capacity(PAGE);
    for (i, row) in session.snapshot.rows.iter().enumerate() {
        if filter != "all" && filter != row.status.group() {
            continue;
        }
        if !query.is_empty()
            && !row
                .relative
                .to_string_lossy()
                .to_lowercase()
                .contains(&query)
        {
            continue;
        }
        if direction.pair(row).is_some() {
            eligible += 1;
            if ids.len() < MAX_SELECTION {
                ids.push(i + 1);
            }
        }
        if total >= offset && entries.len() < PAGE {
            entries.push(describe_row(i, row, direction));
        }
        total += 1;
    }
    Ok(
        json!({"total":total,"offset":offset,"entries":entries,"eligible":eligible,
        "selectable":ids,"maxSelection":MAX_SELECTION,"size":PAGE}),
    )
}

// Resolve every ID and bind the exact direction and collision policy at
// review time. The submission contains only the one-use plan token.
fn review(session: &Session, args: &Value) -> Result<(Plan, Value), String> {
    let direction = Direction::parse(args)?;
    let selected = args["ids"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or_else(invalid)?;
    if selected.len() > MAX_SELECTION {
        return Err(limit());
    }
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    let mut bytes = 0u64;
    let mut existing = 0;
    let mut newer = 0;
    let mut folders = 0;
    let mut cost = 0usize;
    let mut entries = Vec::new();
    for value in selected {
        let i = value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| n.checked_sub(1))
            .ok_or_else(invalid)?;
        let row = session.snapshot.rows.get(i).ok_or_else(invalid)?;
        if !seen.insert(i) {
            return Err(invalid());
        }
        let (src, dest) = direction.pair(row).ok_or_else(invalid)?;
        bytes = bytes.checked_add(src.size).ok_or_else(limit)?;
        cost += row.relative.as_os_str().len() * 2 + 256;
        if cost > MAX_REVIEW {
            return Err(limit());
        }
        if src.directory {
            folders += 1;
        }
        if let Some(file) = dest {
            existing += 1;
            if file.modified > src.modified {
                newer += 1;
            }
        }
        ids.push(i);
        entries.push(describe_row(i, row, direction));
    }
    ids.sort_by_key(|&i| session.snapshot.rows[i].status == Status::Different);
    let token = token()?;
    let result = json!({"plan":token,"count":ids.len(),"bytes":bytes,"existing":existing,
        "newer":newer,"folders":folders,"entries":entries});
    Ok((
        Plan {
            token,
            direction,
            ids,
        },
        result,
    ))
}

fn run_sync(session: &Session, plan: &Plan, progress: &Progress) -> Result<Value, String> {
    let (from, to) = plan.direction.roots(&session.snapshot);
    let rows = &session.snapshot.rows;
    let mut created = HashMap::new();
    let mut reserved = HashSet::new();
    // Do not park an old version under the name of an unselected file
    // or directory. It must remain possible to fill that gap later.
    if plan.direction.policy != Policy::New {
        for row in rows {
            progress.check()?;
            reserved.insert(path_key(&row.relative));
        }
        reserved.extend(from.dirs.keys().cloned());
    }
    let total = plan.ids.len();
    let mut results = Vec::new();
    let mut failed = 0usize;
    let mut completed = 0usize;
    let mut cancelled = false;
    let source = from.root.join(&rows[plan.ids[0]].relative);
    history::track(
        "copy",
        &source.to_string_lossy(),
        &to.root.to_string_lossy(),
        total,
        |entry| {
            for &i in &plan.ids {
                if progress.cancelled() {
                    cancelled = true;
                    break;
                }
                let row = &rows[i];
                let (src, dest) = plan.direction.pair(row).ok_or_else(invalid)?;
                progress.visit(&src.relative);
                let mut status = json!({"id":i+1,"path":src.relative,"ok":false});
                match sync::copy_one(
                    from,
                    to,
                    src,
                    dest,
                    plan.direction.policy,
                    &mut created,
                    &reserved,
                    progress,
                ) {
                    Ok((path, retained)) => {
                        completed += 1;
                        entry.completed = completed;
                        if total == 1 {
                            entry.target = path.to_string_lossy().into_owned();
                        }
                        status["ok"] = true.into();
                        status["output"] = json!(path);
                        status["retained"] = json!(retained);
                    }
                    Err(reason) => {
                        // Always retain error details, even if cancellation
                        // coincided with rollback of a name change.
                        cancelled = progress.cancelled();
                        if !cancelled {
                            failed += 1;
                        }
                        status["error"] = reason.into();
                    }
                }
                results.push(status);
                if cancelled {
                    break;
                }
            }
            entry.cancelled = cancelled;
            if cancelled && completed == 0 && failed == 0 {
                entry.noop = true;
            }
            Ok(())
        },
    )?;
    Ok(
        json!({"completed":completed,"failed":failed,"total":total,"cancelled":cancelled,
        "remaining":total-completed-failed,"entries":results}),
    )
}

fn apply(args: &Value) -> Result<Value, String> {
    let job = job_id(args)?;
    if args.as_object().is_none_or(|map| {
        map.keys()
            .any(|k| !matches!(k.as_str(), "action" | "session" | "job" | "plan"))
    }) {
        return Err(invalid());
    }
    let (session, plan, progress) = {
        let mut s = state();
        let session = s.lookup(args)?;
        if !s.plan.as_ref().is_some_and(|p| args["plan"] == p.token) {
            return Err(stale());
        }
        let progress = s.begin(job)?;
        // Claim the entire snapshot atomically. A simultaneous submission
        // or a replay can no longer obtain the same permissions.
        let plan = s.plan.take().expect("checked plan");
        s.session = None;
        (session, plan, progress)
    };
    let result = run_sync(&session, &plan, &progress);
    state().active = None;
    result
}

pub(crate) fn request(args: &Value) -> Result<Value, String> {
    match args["action"].as_str() {
        Some("scan") => compare(args),
        Some("page") => page(args),
        Some("plan") => {
            let session = state().lookup(args)?;
            let (plan, result) = review(&session, args)?;
            let mut s = state();
            s.lookup(args)?;
            s.plan = Some(plan);
            Ok(result)
        }
        Some("sync") => apply(args),
        Some("status") => {
            let job = job_id(args)?;
            Ok(state()
                .active
                .as_ref()
                .filter(|r| r.job == job)
                .map(|r| r.progress.status())
                .unwrap_or_else(|| json!({"active":false})))
        }
        Some("cancel") => {
            state().cancel(job_id(args)?);
            Ok(Value::Null)
        }
        Some("release") => {
            let mut s = state();
            if s.session
                .as_ref()
                .is_some_and(|session| args["session"] == session.token)
            {
                s.session = None;
                s.plan = None;
            }
            Ok(Value::Null)
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    static LOCK: Mutex<()> = Mutex::new(());
    fn compare_pair(left: &Path, right: &Path, content: bool) -> String {
        request(&json!({"action":"scan","job":token().unwrap(),"left":left,"right":right,"content":content})).unwrap()["session"].as_str().unwrap().to_owned()
    }
    fn request_plan(session: &str, dir: &str, policy: &str, ids: &[u64]) -> Result<Value, String> {
        request(&json!({"action":"plan","session":session,"dir":dir,"policy":policy,"ids":ids}))
    }

    #[test]
    fn only_the_reviewed_ids_are_accepted_and_a_token_cannot_be_replayed() {
        let _l = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let _h = history::TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let left = tmp.path().join("src");
        let right = tmp.path().join("dest");
        fs::create_dir(&left).unwrap();
        fs::create_dir(&right).unwrap();
        fs::write(left.join("a.txt"), "abc").unwrap();
        fs::write(left.join("b.txt"), "bb").unwrap();
        let session = compare_pair(&left, &right, false);
        let rows =
            page(&json!({"session":session,"dir":"ltr","policy":"new","query":"A.t"})).unwrap();
        assert_eq!(rows["total"], 1);
        let id = rows["entries"][0]["id"].as_u64().unwrap();
        for ids in [&[][..], &[id, id], &[0], &[99]] {
            assert!(request_plan(&session, "ltr", "new", ids).is_err());
        }
        assert!(request_plan(&session, "rtl", "new", &[id]).is_err());
        let old = request_plan(&session, "ltr", "new", &[id]).unwrap();
        let review = request_plan(&session, "ltr", "new", &[id]).unwrap();
        let call =
            json!({"action":"sync","session":session,"job":"test-apply","plan":review["plan"]});
        let mut forged = call.clone();
        forged["path"] = json!(left);
        assert!(request(&forged).is_err());
        forged = call.clone();
        forged["plan"] = old["plan"].clone();
        assert!(request(&forged).is_err());
        assert_eq!(fs::read_dir(&right).unwrap().count(), 0);
        let result = request(&call).unwrap();
        assert_eq!(result["completed"], 1, "{result}");
        assert!(request(&call).is_err());
        assert_eq!(fs::read(right.join("a.txt")).unwrap(), b"abc");
        assert!(!right.join("b.txt").exists());
        assert_eq!(fs::read_dir(&right).unwrap().count(), 1);
        history::operations(&json!({"action":"clear"})).unwrap();
    }

    #[test]
    fn unchecked_or_equal_files_never_enter_an_update_plan() {
        let _l = LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let left = tmp.path().join("a");
        let right = tmp.path().join("b");
        for root in [&left, &right] {
            fs::create_dir(root).unwrap();
            fs::write(root.join("v"), b"equal").unwrap();
        }
        for check in [false, true] {
            let session = compare_pair(&left, &right, check);
            assert!(request_plan(&session, "ltr", "update", &[1]).is_err());
            assert!(request_plan(&session, "rtl", "keepBoth", &[1]).is_err());
            request(&json!({"session":session,"action":"release"})).unwrap();
            assert!(request_plan(&session, "ltr", "new", &[1]).is_err());
        }
        let job = token().unwrap();
        request(&json!({"action":"cancel","job":job})).unwrap();
        assert!(compare(&json!({"job":job,"left":left,"right":right})).is_err());
    }
}
