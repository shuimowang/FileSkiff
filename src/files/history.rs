//! Session-local history with durable receipts for unfinished copies. A successful shell call is not enough to make an
//! operation reversible. Replays always move the verified handle, never delete.
use super::{
    child_path,
    copying::{self, Recovery},
    identity::{Identity, canonical, identify, inspect, local, open, stable},
    move_handle_no_replace, path_key,
};
use crate::{batch_rename::Receipt as RenameReceipt, i18n::t};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
};

const LIMIT: usize = 100;
// Keep a large batch as one unit. Older receipts may be dropped, but never
// retain just some names of an operation or expose the filename list in status.
const RENAME_BUDGET: usize = 16 * 1024 * 1024;

#[derive(Clone)]
enum Reversible {
    Single(Step),
    Batch(Arc<RenameReceipt>),
}
pub(crate) type Changes = Vec<(String, String)>;

impl Reversible {
    fn replay(&self, redo: bool) -> Result<Changes, String> {
        match self {
            Self::Batch(batch) => batch.replay(redo),
            Self::Single(step) => {
                step.replay(redo)?;
                let (from, to) = if redo {
                    (&step.from, &step.to)
                } else {
                    (&step.to, &step.from)
                };
                Ok(vec![(crate::clean_path(from), crate::clean_path(to))])
            }
        }
    }
}

fn changed() -> String {
    t(
        "项目或所在目录已变化，已停止操作。",
        "The item or its folder changed. No action taken.",
    )
    .into()
}

fn occupied() -> String {
    t(
        "目标位置已有同名项目，未覆盖。",
        "An item already occupies the destination. Nothing was replaced.",
    )
    .into()
}

#[derive(Clone)]
struct Step {
    from: PathBuf,
    to: PathBuf,
    item: Identity,
    old_parent: Identity,
    new_parent: Identity,
}

impl Step {
    fn capture(source: &Path, target: &Path) -> Option<Self> {
        if !local(source) || !local(target) || !missing(target) {
            return None;
        }
        let from = canonical(source)?;
        let parent = canonical(target.parent()?)?;
        let to = child_path(&parent, target.file_name()?.to_str()?).ok()?;
        let file = open(
            &from,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .ok()?;
        let item = stable(&file)?;
        let old_parent = inspect(from.parent()?)?;
        let new_parent = inspect(&parent)?;
        if old_parent.volume != item.volume || new_parent.volume != item.volume {
            return None;
        }
        Some(Self {
            from,
            to,
            item,
            old_parent,
            new_parent,
        })
    }

    fn confirmed(&self, path: &str) -> bool {
        path_key(Path::new(path)) == path_key(&self.to)
            && missing(&self.from)
            && inspect(&self.to) == Some(self.item)
    }

    fn replay(&self, redo: bool) -> Result<(), String> {
        let (source, target) = if redo {
            (&self.from, &self.to)
        } else {
            (&self.to, &self.from)
        };
        // Deny rename/deletion of both parent folders until publication.
        let guard = |path: &Path, expected: Identity| {
            let parent = path.parent().ok_or_else(changed)?;
            let file = open(parent, FILE_TRAVERSE, FILE_SHARE_READ | FILE_SHARE_WRITE)
                .map_err(|_| changed())?;
            if identify(&file) != Some(expected) || canonical(parent).as_deref() != Some(parent) {
                return Err(changed());
            }
            Ok(file)
        };
        let _from = guard(&self.from, self.old_parent)?;
        let _to = guard(&self.to, self.new_parent)?;
        let file = open(source, DELETE, FILE_SHARE_READ).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => t(
                "项目已不在记录的位置，请刷新目录后核对。",
                "The item is no longer at the recorded location. Refresh the folder to check.",
            )
            .into(),
            _ => super::name_error(t("移动项目", "move the item"), e),
        })?;
        if identify(&file) != Some(self.item) || canonical(source).as_ref() != Some(source) {
            return Err(changed());
        }
        if !missing(target) {
            return Err(occupied());
        }
        // Steps contain verified canonical, local disk paths. Preserve their
        // extended form at the Win32 boundary, just as on the original move.
        move_handle_no_replace(&file, &copying::extended(target)).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => occupied(),
            _ => super::name_error(t("移动项目", "move the item"), e),
        })
    }
}

fn missing(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

#[derive(Serialize, Default)]
pub(super) struct Entry {
    id: u64,
    kind: &'static str,
    time: u64,
    pub(super) source: String,
    pub(super) target: String,
    pub(super) count: usize,
    pub(super) completed: usize,
    #[serde(rename = "copyFailures")]
    pub(super) copy_failures: usize,
    restored: bool,
    persisted: bool,
    #[serde(skip)]
    pub(super) recovery: Option<Recovery>,
    state: &'static str,
    error: String,
    undone: bool,
    #[serde(skip)]
    pub(super) cancelled: bool,
    #[serde(skip)]
    pub(super) noop: bool,
    #[serde(skip)]
    step: Option<Reversible>,
}

impl Entry {
    // A simple undo cannot re-create an overwritten item. In a mixed batch
    // never advertise the reversible sibling as an undo for the whole move.
    pub(super) fn batch_with_replacement(&mut self, count: usize, folder: &Path) {
        self.target = folder.to_string_lossy().into_owned();
        self.step = None;
        self.count = count;
    }
    pub(super) fn prepare(&mut self, source: &Path, target: &Path) {
        self.step = Step::capture(source, target).map(Reversible::Single);
    }

    fn finish(&mut self, error: Option<&String>) {
        self.time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        self.completed = self.completed.min(self.count);
        self.state = if error.is_none()
            && self.error.is_empty()
            && !self.cancelled
            && self.completed == self.count
        {
            "done"
        } else if self.completed > 0 {
            "partial"
        } else if self.cancelled {
            "cancelled"
        } else {
            "failed"
        };
        if let Some(error) = error {
            self.error.clone_from(error);
        }
        // Batches have already verified the locked handles at commit. Single
        // shell operations must still prove the returned path matches.
        if self.state != "done"
            || matches!(self.step.as_ref(),
              Some(Reversible::Single(step)) if !step.confirmed(&self.target))
        {
            self.step = None;
        }
    }
}

struct History {
    items: VecDeque<Entry>,
    next: u64,
    active: usize,
    replaying: bool,
}

static HISTORY: Mutex<History> = Mutex::new(History {
    items: VecDeque::new(),
    next: 1,
    active: 0,
    replaying: false,
});

fn history() -> std::sync::MutexGuard<'static, History> {
    HISTORY.lock().unwrap_or_else(|e| e.into_inner())
}

fn busy() -> String {
    t(
        "文件操作尚未结束，请稍后再试。",
        "Wait for the current file operation to finish.",
    )
    .into()
}

impl History {
    fn reserve_id(&mut self) -> u64 {
        // Keep unresolved disk-backed copies discoverable when the user
        // completes more than LIMIT unrelated operations in this window.
        if self.items.len() >= LIMIT
            && let Some(i) = self.items.iter().position(|e| !e.persisted)
        {
            self.items.remove(i);
        }
        let id = self.next;
        self.next += 1;
        id
    }

    fn trim_batches(&mut self) {
        let mut used = 0usize;
        for item in self.items.iter_mut().rev() {
            if let Some(Reversible::Batch(batch)) = &item.step {
                let more_recent = used != 0;
                used = used.saturating_add(batch.storage_bytes());
                if more_recent && used > RENAME_BUDGET {
                    item.step = None;
                }
            }
        }
    }

    fn next_step(&self, redo: bool) -> Option<&Entry> {
        let mut steps = self
            .items
            .iter()
            .filter(|e| e.step.is_some() && e.undone == redo);
        if redo {
            steps.next()
        } else {
            steps.next_back()
        }
    }

    fn status(&self) -> Value {
        let busy = self.replaying || self.active > 0;
        let undo = self.next_step(false).map(|e| e.id);
        let redo = self.next_step(true).map(|e| e.id);
        let items = self
            .items
            .iter()
            .rev()
            .map(|entry| {
                let mut value = json!(entry);
                if entry.kind == "batchRename" {
                    value["reversible"] = entry.step.is_some().into();
                }
                value
            })
            .collect::<Vec<_>>();
        json!({"items":items,
            "canUndo":!busy && undo.is_some(),"canRedo":!busy && redo.is_some(),
            "undoId":undo,"redoId":redo,"busy":busy})
    }
}

pub(super) fn track<T>(
    kind: &'static str,
    source: &str,
    target: &str,
    count: usize,
    action: impl FnOnce(&mut Entry) -> Result<T, String>,
) -> Result<T, String> {
    {
        let mut history = history();
        if history.replaying {
            return Err(busy());
        }
        history.active += 1;
    }
    let mut entry = Entry {
        kind,
        source: source.into(),
        target: target.into(),
        count,
        ..Default::default()
    };
    let outcome = action(&mut entry);
    entry.finish(outcome.as_ref().err());
    entry.persisted = entry.recovery.as_ref().is_some_and(Recovery::persisted);
    let mut history = history();
    history.active -= 1;
    if !entry.noop {
        if entry.completed > 0 {
            for item in history.items.iter_mut().filter(|item| item.undone) {
                item.step = None;
            }
        }
        entry.id = history.reserve_id();
        let trim = entry.recovery.is_some();
        let review = (trim && entry.copy_failures > 0 && !entry.cancelled).then_some(entry.id);
        let batch = matches!(&entry.step, Some(Reversible::Batch(_)));
        history.items.push_back(entry);
        if batch {
            history.trim_batches();
        }
        if trim {
            let mut remaining = 8 * 1024 * 1024;
            for item in history.items.iter_mut().rev() {
                if let Some(plan) = &mut item.recovery {
                    plan.trim(&mut remaining);
                }
            }
        }
        drop(history);
        if let Some(id) = review {
            super::transfer_control::bind_recovery(id);
        }
    }
    outcome
}

/// Keep the normal operation gate held from the first file lock through the
/// last publish. A failed or partial rollback must never enable undo of a subset.
pub(crate) fn track_batch_rename(
    source: &str,
    target: &str,
    count: usize,
    action: impl FnOnce() -> Result<(Value, Option<RenameReceipt>), String>,
) -> Result<Value, String> {
    track("batchRename", source, target, count, |entry| {
        let (out, receipt) = action()?;
        if out["applied"] == true {
            entry.completed = count;
            entry.step = receipt.map(|r| Reversible::Batch(Arc::new(r)));
        } else {
            entry.completed = out["failures"].as_array().map_or(0, Vec::len);
            entry.error = crate::batch_rename::failure_message(&out);
        }
        Ok(out)
    })
}

pub(crate) fn can_review_copy(id: u64) -> bool {
    // A queued task receipt can outlive cleared, completed or evicted history.
    HISTORY.try_lock().is_ok_and(|journal| {
        journal
            .items
            .iter()
            .any(|e| e.id == id && e.copy_failures > 0 && e.recovery.is_some() && !e.cancelled)
    })
}

fn stale() -> String {
    t(
        "操作记录已变化，请刷新后重试。",
        "History changed. Refresh and try again.",
    )
    .into()
}

pub fn copy_failures(args: &Value) -> Result<Value, String> {
    let id = args["id"].as_u64().ok_or_else(stale)?;
    let (mut plan, total, completed) = {
        let journal = history();
        if journal.replaying {
            return Err(busy());
        }
        let item = journal
            .items
            .iter()
            .find(|item| item.id == id)
            .ok_or_else(stale)?;
        (
            item.recovery.clone().ok_or_else(stale)?,
            item.count,
            item.completed,
        )
    };
    // Never hold the history mutex while consulting the filesystem.
    plan.check();
    Ok(plan.view(id, total, completed))
}

pub fn copy_retry(args: &Value) -> Result<Value, String> {
    let id = args["id"].as_u64().ok_or_else(stale)?;
    let mut plan = {
        let mut journal = history();
        if journal.replaying || journal.active != 0 {
            return Err(busy());
        }
        let item = journal
            .items
            .iter()
            .find(|entry| entry.id == id)
            .ok_or_else(stale)?;
        let plan = item.recovery.clone().ok_or_else(stale)?;
        // Reuse the undo/redo gate so this entry cannot be cleared, evicted
        // or replayed twice while its copy is in flight.
        journal.replaying = true;
        plan
    };
    let outcome = plan.retry(args);
    // A retry redraws the entire list, including unchecked or cancelled
    // inputs. Revalidate those paths without holding the history mutex.
    if outcome.is_ok() {
        plan.check();
    }
    let mut journal = history();
    journal.replaying = false;
    let attempt = outcome?;
    if attempt.copied > 0 {
        for entry in journal.items.iter_mut().filter(|entry| entry.undone) {
            entry.step = None;
        }
    }
    let item = journal
        .items
        .iter_mut()
        .find(|entry| entry.id == id)
        .ok_or_else(stale)?;
    item.completed += attempt.copied;
    item.copy_failures = item.count - item.completed;
    if item.restored
        && let Some(name) = plan.first_pending()
    {
        name.clone_into(&mut item.source);
    }
    if item.count == 1
        && let Some(path) = attempt.output
    {
        item.target = path;
    }
    item.cancelled = attempt.cancelled;
    item.error.clear();
    let error = (item.copy_failures != 0).then(|| plan.message(item.completed, item.count));
    item.finish(error.as_ref());
    let mut response = plan.view(id, item.count, item.completed);
    response["copied"] = attempt.copied.into();
    response["cancelled"] = attempt.cancelled.into();
    item.persisted = plan.persisted();
    item.restored &= item.copy_failures != 0;
    item.recovery = (item.copy_failures != 0).then_some(plan);
    let pending = item.recovery.is_some() && !item.cancelled;
    drop(journal);
    if pending {
        super::transfer_control::bind_recovery(id);
    }
    Ok(response)
}

fn restore_copies(rescan: bool) {
    // A second window may release a task after this window has started.
    // Rescan on an explicit history visit, never while polling progress.
    static SCANNED: Mutex<bool> = Mutex::new(false);
    let mut scanned = SCANNED.lock().unwrap_or_else(|e| e.into_inner());
    if (*scanned && !rescan) || history().replaying {
        return;
    }
    let tasks = copying::restored();
    let mut journal = history();
    if journal.replaying {
        return;
    }
    *scanned = true;
    for task in tasks.into_iter().rev() {
        let id = journal.reserve_id();
        let entry = Entry {
            id,
            kind: "copy",
            source: task.first,
            target: task.target,
            time: task.time,
            count: task.total,
            completed: task.completed,
            copy_failures: task.total - task.completed,
            restored: true,
            persisted: true,
            state: if task.completed == 0 {
                "failed"
            } else {
                "partial"
            },
            recovery: Some(task.recovery),
            ..Entry::default()
        };
        journal.items.push_front(entry);
    }
}

fn forget(id: Option<u64>) -> Result<Value, String> {
    let mut journal = history();
    if journal.replaying || journal.active != 0 {
        return Err(busy());
    }
    if let Some(id) = id
        && !journal
            .items
            .iter()
            .any(|item| item.id == id && item.persisted)
    {
        return Err(stale());
    }
    journal.replaying = true;
    let mut selected: Vec<_> = journal
        .items
        .iter_mut()
        .filter(|e| e.persisted && id.is_none_or(|id| e.id == id))
        .filter_map(|e| e.recovery.take().map(|plan| (e.id, plan)))
        .collect();
    drop(journal);
    // Retire only receipts for the displayed selection. Do not open an
    // input, output, or an unclaimed record belonging to another window.
    let result = selected.iter().try_for_each(|(_, plan)| plan.discard());
    let mut journal = history();
    for (key, plan) in selected.drain(..) {
        if let Some(entry) = journal.items.iter_mut().find(|e| e.id == key) {
            entry.persisted = plan.persisted();
            entry.recovery = Some(plan);
        }
    }
    journal.replaying = false;
    result?;
    journal.items.retain(|e| id.is_some_and(|key| e.id != key));
    Ok(journal.status())
}

pub fn operations(args: &Value) -> Result<Value, String> {
    let action = args["action"].as_str().unwrap_or("");
    if action == "status" {
        restore_copies(args["restore"] == true);
        return Ok(history().status());
    }
    if action == "clear" {
        return forget(None);
    }
    if action == "dismiss" {
        return forget(Some(args["id"].as_u64().ok_or_else(stale)?));
    }
    let redo = match action {
        "undo" => false,
        "redo" => true,
        _ => return Err(t("未知记录操作。", "Unknown history action.").into()),
    };
    let requested = args
        .get("id")
        .map(|v| v.as_u64().ok_or_else(stale))
        .transpose()?;
    replay_history(redo, requested).map(|(state, _)| state)
}

/// Return exact path pairs only to the caller performing the replay, not to
/// readers of history or UI snapshots.
pub(crate) fn replay_history(
    redo: bool,
    requested: Option<u64>,
) -> Result<(Value, Changes), String> {
    let mut journal = history();
    if journal.replaying || journal.active != 0 {
        return Err(busy());
    }
    let entry = journal
        .next_step(redo)
        .ok_or_else(|| t("没有可恢复的操作。", "No reversible operation."))?;
    if requested.is_some_and(|v| v != entry.id) {
        return Err(t(
            "操作记录已变化，请刷新后重试。",
            "History changed. Refresh and try again.",
        )
        .into());
    }
    let id = entry.id;
    let step = entry
        .step
        .clone()
        .expect("next_step only selects reversible entries");
    journal.replaying = true;
    drop(journal);
    let outcome = step.replay(redo);
    let mut journal = history();
    journal.replaying = false;
    let changes = outcome?;
    let entry = journal
        .items
        .iter_mut()
        .find(|e| e.id == id)
        .ok_or_else(stale)?;
    entry.undone = !redo;
    Ok((journal.status(), changes))
}

#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{rename, transfer};
    use tempfile::{TempDir, tempdir};

    struct Sample {
        _lock: std::sync::MutexGuard<'static, ()>,
        root: TempDir,
    }
    impl Sample {
        fn new() -> Self {
            let lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            command("clear").unwrap();
            Self {
                _lock: lock,
                root: tempdir().unwrap(),
            }
        }
        fn path(&self, name: &str) -> String {
            self.root.path().join(name).to_str().unwrap().into()
        }
    }
    fn command(action: &str) -> Result<Value, String> {
        operations(&json!({"action":action}))
    }

    #[test]
    fn receipts_are_bound_to_the_actual_partial_copy_and_expire_after_retry_or_clear() {
        let sample = Sample::new();
        let mut ids = Vec::new();
        let mut destinations = Vec::new();
        let mut held = Vec::new();
        for n in 0..2 {
            let dir = sample.root.path().join(format!("group-{n}"));
            let dest = sample.root.path().join(format!("out-{n}"));
            fs::create_dir(&dir).unwrap();
            fs::create_dir(&dest).unwrap();
            let a = dir.join("a.txt");
            let b = dir.join("b.txt");
            fs::write(&a, format!("done {n}")).unwrap();
            fs::write(&b, format!("pending {n}")).unwrap();
            held.push(fs::OpenOptions::new().write(true).open(&b).unwrap());
            let paths = [a.display().to_string(), b.display().to_string()];
            let control = crate::files::TransferControl::new();
            assert!(
                control
                    .run(|| transfer(&paths, dest.to_str().unwrap(), false))
                    .is_err()
            );
            let id = control.recovery().expect("recoverable copy");
            assert!(can_review_copy(id));
            let failed = copy_failures(&json!({"id":id})).unwrap();
            assert_eq!(failed["items"].as_array().unwrap().len(), 1);
            assert_eq!(failed["items"][0]["path"], paths[1]);
            assert_eq!(
                fs::read_to_string(dest.join("a.txt")).unwrap(),
                format!("done {n}")
            );
            assert!(!dest.join("b.txt").exists());
            ids.push(id);
            destinations.push(dest);
        }
        assert_ne!(ids[0], ids[1]);
        drop(held);
        let data = copy_failures(&json!({"id":ids[0]})).unwrap();
        copy_retry(
            &json!({"id":ids[0],"revision":data["revision"],"ids":[data["items"][0]["id"]]}),
        )
        .unwrap();
        assert_eq!(
            fs::read_to_string(destinations[0].join("b.txt")).unwrap(),
            "pending 0"
        );
        assert!(!destinations[1].join("b.txt").exists());
        assert!(!can_review_copy(ids[0]) && can_review_copy(ids[1]));
        command("clear").unwrap();
        assert!(!can_review_copy(ids[1]));
    }
    #[test]
    fn retry_only_the_requested_failures_once_even_with_colliding_names() {
        let sample = Sample::new();
        let dest = sample.path("destination");
        fs::create_dir(&dest).unwrap();
        let source: Vec<_> = (1..=4)
            .map(|n| {
                let parent = sample.path(&format!("item-{n}"));
                fs::create_dir(&parent).unwrap();
                let path = Path::new(&parent).join("readme.txt");
                fs::write(&path, n.to_string()).unwrap();
                path.to_str().unwrap().to_owned()
            })
            .collect();
        let block = |i: usize| fs::OpenOptions::new().write(true).open(&source[i]).unwrap();
        let first = block(0);
        let third = block(2);
        assert!(transfer(&source, &dest, false).is_err());
        let row = command("status").unwrap()["items"][0].clone();
        assert_eq!(row["completed"], 2);
        assert_eq!(row["copyFailures"], 2);
        assert_eq!(row["state"], "partial");
        let key = json!({"id":row["id"]});
        let failures = copy_failures(&key).unwrap();
        assert_eq!(failures["items"][0]["path"], source[0]);
        assert_eq!(failures["items"][1]["path"], source[2]);
        assert_eq!(failures["items"][0]["retryable"], true);
        let request = json!({"id":row["id"],"revision":failures["revision"],"ids":[1]});
        for bad in [
            json!([]),
            json!([1, 1]),
            json!([2]),
            json!([4]),
            json!([1, 9]),
            json!(null),
        ] {
            let mut invalid = request.clone();
            invalid["ids"] = bad;
            assert!(copy_retry(&invalid).is_err());
        }
        let mut injected = request.clone();
        injected["path"] = json!(sample.root.path());
        assert!(copy_retry(&injected).is_err());
        drop(first);
        let receipt = copy_retry(&request).unwrap();
        assert_eq!(receipt["copied"], 1);
        assert_eq!(receipt["completed"], 3);
        assert_eq!(receipt["items"][0]["path"], source[2]);
        assert!(copy_retry(&request).is_err());
        drop(third);
        let retry = json!({"id":row["id"],"revision":receipt["revision"]});
        let barrier = std::sync::Barrier::new(2);
        let run = || {
            barrier.wait();
            copy_retry(&retry)
        };
        std::thread::scope(|scope| {
            let other = scope.spawn(run);
            assert_ne!(run().is_ok(), other.join().unwrap().is_ok());
        });
        let final_state = command("status").unwrap();
        assert_eq!(final_state["items"].as_array().unwrap().len(), 1);
        assert_eq!(final_state["items"][0]["completed"], 4);
        assert_eq!(final_state["items"][0]["state"], "done");
        assert_eq!(final_state["items"][0]["copyFailures"], 0);
        let mut saved = fs::read_dir(&dest)
            .unwrap()
            .map(|p| fs::read_to_string(p.unwrap().path()).unwrap())
            .collect::<Vec<_>>();
        saved.sort();
        assert_eq!(saved, ["1", "2", "3", "4"]);
        command("clear").unwrap();
        assert!(copy_failures(&key).is_err());
        assert!(copy_retry(&retry).is_err());
    }

    #[test]
    fn dismiss_is_scoped_and_new_activity_does_not_evict_pinned_copies() {
        let sample = Sample::new();
        let source = sample.path("unrelated");
        let target = sample.path("renamed");
        fs::write(&source, b"original").unwrap();
        rename(&source, "renamed").unwrap();
        let row = command("status").unwrap()["items"][0].clone();
        assert!(operations(&json!({"action":"dismiss","id":row["id"]})).is_err());
        assert!(operations(&json!({"action":"dismiss"})).is_err());
        assert_eq!(
            command("status").unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(fs::read(&target).unwrap(), b"original");
        let mut local = History {
            items: VecDeque::new(),
            next: 1,
            active: 0,
            replaying: false,
        };
        for n in 0..LIMIT + 4 {
            let id = local.reserve_id();
            local.items.push_back(Entry {
                id,
                persisted: n == 0,
                ..Entry::default()
            });
        }
        assert_eq!(local.items.len(), LIMIT);
        assert_eq!(local.items.front().unwrap().id, 1);
        assert_eq!(local.items[1].id, 6);
    }

    #[test]
    fn retry_cannot_follow_a_replacement_directory_or_an_identical_new_file() {
        let sample = Sample::new();
        let src = sample.path("src.txt");
        let dest = sample.path("target");
        let original = sample.path("prior-target");
        fs::write(&src, b"sample").unwrap();
        fs::create_dir(&dest).unwrap();
        let busy = fs::OpenOptions::new().write(true).open(&src).unwrap();
        assert!(transfer(std::slice::from_ref(&src), &dest, false).is_err());
        drop(busy);
        let row = command("status").unwrap()["items"][0].clone();
        let key = json!({"id":row["id"]});
        let state = copy_failures(&key).unwrap();
        assert_eq!(state["items"][0]["retryable"], true);
        let retry = json!({"id":row["id"],"revision":state["revision"]});
        fs::rename(&dest, &original).unwrap();
        fs::create_dir(&dest).unwrap();
        assert_eq!(copy_failures(&key).unwrap()["items"][0]["retryable"], false);
        assert!(copy_retry(&retry).is_err());
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
        fs::remove_dir(&dest).unwrap();
        fs::rename(&original, &dest).unwrap();
        fs::rename(&src, sample.path("original.txt")).unwrap();
        fs::write(&src, b"sample").unwrap();
        let rejected = copy_retry(&retry).unwrap();
        assert_eq!(rejected["copied"], 0);
        assert_eq!(rejected["failed"], 1);
        assert_eq!(rejected["items"][0]["retryable"], false);
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 0);
        command("clear").unwrap();
    }

    #[test]
    fn long_rename_is_reversible_without_overwriting_a_sibling() {
        let sample = Sample::new();
        let dir = (0..8).fold(sample.root.path().to_path_buf(), |p, n| {
            p.join(format!("folder-{n}-{}", "界".repeat(38)))
        });
        fs::create_dir_all(&dir).unwrap();
        let before = dir.join("first.txt");
        let second = dir.join("second.txt");
        fs::write(&before, "original").unwrap();
        fs::write(&second, "untouched").unwrap();
        let id = inspect(&before).unwrap();
        let input = before.to_str().unwrap();
        assert!(input.encode_utf16().count() > 350);
        assert!(rename(input, "second.txt").is_err());
        assert_eq!(fs::read_to_string(&second).unwrap(), "untouched");
        let output = PathBuf::from(rename(input, "edited.txt").unwrap());
        assert!(inspect(&output) == Some(id));
        assert_eq!(command("status").unwrap()["canUndo"], true);
        command("undo").unwrap();
        assert!(inspect(&before) == Some(id));
        assert!(!output.exists());
        command("redo").unwrap();
        assert!(inspect(&output) == Some(id));
        assert_eq!(fs::read_to_string(&output).unwrap(), "original");
    }

    #[test]
    fn rename_replay_preserves_conflicting_and_replaced_files() {
        let sample = Sample::new();
        let before = sample.path("答复 ①.txt");
        fs::write(&before, b"original").unwrap();
        let after = rename(&before, "reply.txt").unwrap();
        let state = command("status").unwrap();
        assert_eq!(state["canUndo"], true, "{state}");
        assert_eq!(state["items"][0]["target"], after);
        assert!(operations(&json!({"action":"undo","id":0})).is_err());
        fs::write(&before, b"keep").unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(&before).unwrap(), b"keep");
        assert_eq!(fs::read(&after).unwrap(), b"original");
        fs::remove_file(&before).unwrap();
        assert_eq!(command("undo").unwrap()["canRedo"], true);
        assert_eq!(fs::read(&before).unwrap(), b"original");
        command("redo").unwrap();
        fs::rename(&after, sample.path("parked")).unwrap();
        fs::write(&after, b"replacement").unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(&after).unwrap(), b"replacement");
        assert!(!Path::new(&before).exists());
    }

    #[test]
    fn shell_move_and_copy_use_real_receipts() {
        let sample = Sample::new();
        let src = sample.path("a.txt");
        let dst = sample.path("folder");
        fs::write(&src, b"first").unwrap();
        fs::create_dir(&dst).unwrap();
        let moved = transfer(std::slice::from_ref(&src), &dst, true).unwrap();
        let state = command("status").unwrap();
        assert_eq!(state["items"][0]["completed"], 1, "{state}");
        assert_eq!(state["canUndo"], true, "{state}");
        assert_eq!(moved.len(), 1);
        assert_eq!(fs::read(&moved[0]).unwrap(), b"first");
        command("undo").unwrap();
        command("redo").unwrap();
        command("undo").unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"first");
        let second = sample.path("b.txt");
        fs::write(&second, b"second").unwrap();
        let copied = transfer(&[src.clone(), second], &dst, false).unwrap();
        assert_eq!(copied.len(), 2);
        let state = command("status").unwrap();
        assert_eq!(state["items"][0]["completed"], 2, "{state}");
        assert_eq!(state["items"][0]["kind"], "copy");
        assert_eq!(state["canUndo"], false);
        assert_eq!(state["canRedo"], false);
        assert!(command("redo").is_err());
        command("clear").unwrap();
        assert_eq!(fs::read(&src).unwrap(), b"first");
    }

    #[test]
    fn multi_move_counts_roots_and_cut_transfer_is_one_entry() {
        let sample = Sample::new();
        let dir = sample.path("tree");
        let file = sample.path("another");
        let nested = sample.path(r"tree\nested");
        let dest = sample.path("out");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(&dest).unwrap();
        fs::write(&file, b"test").unwrap();
        fs::write(&nested, b"nested").unwrap();
        transfer(&[dir, nested, file], &dest, true).unwrap();
        let status = command("status").unwrap();
        let row = &status["items"][0];
        assert_eq!(row["count"], 2);
        assert_eq!(row["completed"], 2, "{status}");
        assert_eq!(row["state"], "done");
        assert_eq!(status["canUndo"], false);
        assert_eq!(
            fs::read(sample.path(r"out\tree\nested")).unwrap(),
            b"nested"
        );

        // Exercise the same transfer path as a cut/paste, without touching
        // the system clipboard or relying on its current contents.
        let cut = sample.path(r"out\another");
        let root = sample.path("");
        track("paste", &cut, &root, 1, |entry| {
            crate::files::transfer_items(std::slice::from_ref(&cut), &root, true, entry)
        })
        .unwrap();
        let status = command("status").unwrap();
        assert_eq!(status["items"].as_array().unwrap().len(), 2);
        assert_eq!(status["items"][0]["kind"], "paste");
        assert_eq!(status["canUndo"], true, "{status}");
        command("undo").unwrap();
        assert_eq!(fs::read(&cut).unwrap(), b"test");
    }

    #[test]
    fn history_is_bounded_and_cannot_be_cleared_mid_operation() {
        let _sample = Sample::new();
        for _ in 0..LIMIT + 2 {
            track("copy", "source", "destination", 1, |entry| {
                assert!(command("clear").is_err());
                entry.completed = 1;
                Ok(())
            })
            .unwrap();
        }
        track("recycle", "sample", "", 1, |entry| {
            entry.cancelled = true;
            Ok(())
        })
        .unwrap();
        let status = command("status").unwrap();
        assert_eq!(status["items"].as_array().unwrap().len(), LIMIT);
        assert_eq!(status["items"][0]["state"], "cancelled");
        assert_eq!(command("clear").unwrap()["items"], json!([]));
    }

    #[test]
    fn replaced_parent_and_later_hard_link_are_rejected() {
        let sample = Sample::new();
        let srcdir = sample.path("old");
        let dst = sample.path("new");
        fs::create_dir(&srcdir).unwrap();
        fs::create_dir(&dst).unwrap();
        let file = sample.path(r"old\test");
        fs::write(&file, b"data").unwrap();
        let new = transfer(&[file], &dst, true).unwrap().remove(0);
        assert_eq!(command("status").unwrap()["canUndo"], true);
        fs::rename(&srcdir, sample.path("retained")).unwrap();
        fs::create_dir(&srcdir).unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(&new).unwrap(), b"data");
        let file = rename(&new, "again").unwrap();
        fs::hard_link(&file, sample.path("another link")).unwrap();
        assert!(command("undo").is_err());
        assert_eq!(fs::read(file).unwrap(), b"data");
    }

    #[test]
    fn folder_history_branch_and_errors() {
        let sample = Sample::new();
        let initial = sample.path("original");
        fs::create_dir(&initial).unwrap();
        let renamed = rename(&initial, "first").unwrap();
        let second = rename(&renamed, "second").unwrap();
        assert!(rename(&second, "CON").is_err());
        let status = command("status").unwrap();
        assert_eq!(status["items"][0]["state"], "failed");
        assert_eq!(status["items"][1]["id"], status["undoId"]);
        command("undo").unwrap();
        command("undo").unwrap();
        assert!(Path::new(&initial).is_dir());
        command("redo").unwrap();
        let latest = rename(&renamed, "different").unwrap();
        assert!(Path::new(&latest).is_dir());
        assert!(command("redo").is_err());
        let _: Result<(), String> = track("copy", "sample", "target", 2, |entry| {
            entry.completed = 1;
            Err("fixture error".into())
        });
        let state = command("status").unwrap();
        assert_eq!(state["items"][0]["state"], "partial");
        assert_eq!(state["items"][0]["completed"], 1);
        assert_eq!(state["items"][0]["error"], "fixture error");
    }
}
