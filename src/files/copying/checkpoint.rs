//! Durable intent and completion receipts for staged copies. A process can be
//! killed between the NTFS rename and the receipt. Such an item must be
//! reviewed by the user, never offered for a blind second copy.
use super::{Directory, Input, Recovery, identity};
use crate::{copy_log::Log, i18n::t};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

static STORAGE: OnceLock<PathBuf> = OnceLock::new();

pub fn set_copy_storage(storage: &Path) {
    let _ = STORAGE.set(storage.to_owned());
}

#[derive(Serialize, Deserialize)]
struct Manifest<T> {
    version: u8,
    time: u64,
    destination: PathBuf,
    directory: identity::Identity,
    inputs: T,
}

#[derive(Serialize, Deserialize)]
enum Event {
    Publishing(usize),
    Copied(usize),
    Failed(usize, String),
    Closed,
}

enum State {
    Pending,
    Publishing,
    Copied,
    Failed(String),
}

pub(super) struct Pending {
    pub id: usize,
    pub source: Input,
    pub reason: String,
    pub retryable: bool,
}

pub(in crate::files) struct Restored {
    pub time: u64,
    pub first: String,
    pub target: String,
    pub total: usize,
    pub completed: usize,
    pub recovery: Recovery,
}

// A read-only review and an in-progress retry can temporarily share the
// handle. Other windows cannot claim this log until its owner has exited.
#[derive(Clone)]
pub(super) struct Ticket(Arc<Mutex<Option<Log>>>);

#[derive(Clone, Copy, Default)]
pub(super) struct Slot<'a> {
    pub ticket: Option<&'a Ticket>,
    pub id: usize,
}

fn log_error() -> String {
    t(
        "无法更新复制记录，请检查系统盘的可用空间和写入权限。",
        "Could not update the copy record. Check free space and write permissions on the system drive.",
    ).into()
}

impl Ticket {
    fn hold(log: Log) -> Self {
        Self(Arc::new(Mutex::new(Some(log))))
    }

    pub(super) fn start(dir: &Directory, inputs: &[Input]) -> Option<Self> {
        Self::create(STORAGE.get()?, dir, inputs)
    }

    fn create(storage: &Path, dir: &Directory, inputs: &[Input]) -> Option<Self> {
        if !Recovery::fits(inputs) {
            return None;
        }
        let manifest = Manifest {
            version: 1,
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()?
                .as_millis() as u64,
            destination: dir.path.clone(),
            directory: dir.identity,
            inputs,
        };
        let encoded = serde_json::to_vec(&manifest).ok()?;
        if encoded.len() > 1024 * 1024 {
            return None;
        }
        Log::create(storage, &encoded).ok().map(Self::hold)
    }

    pub(super) fn active(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    fn record(&self, event: Event) -> Result<(), String> {
        let data = serde_json::to_vec(&event).map_err(|_| log_error())?;
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let Some(log) = held.as_mut() else {
            return Ok(());
        };
        if log.append(&data).is_err() {
            // Only downgrade to session-only retry if there is no longer a
            // durable plan that could misrepresent the next rename as pending.
            log.remove().map_err(|_| log_error())?;
            *held = None;
        }
        Ok(())
    }

    pub(super) fn discard(&self) -> Result<(), String> {
        let mut held = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(log) = held.as_mut() {
            // A tombstone also covers interruption during removal.
            let closed = serde_json::to_vec(&Event::Closed).map_err(|_| log_error())?;
            let marked = log.append(&closed).is_ok();
            if log.remove().is_err() && !marked {
                return Err(log_error());
            }
            *held = None;
        }
        Ok(())
    }
}

impl Slot<'_> {
    pub(super) fn publishing(self) -> Result<(), String> {
        if let Some(ticket) = self.ticket {
            ticket.record(Event::Publishing(self.id))?;
        }
        Ok(())
    }

    pub(super) fn finish(self, result: &Result<PathBuf, String>) {
        if let Some(ticket) = self.ticket {
            let event = match result {
                Ok(_) => Event::Copied(self.id),
                Err(reason) => Event::Failed(
                    self.id,
                    reason[..reason.floor_char_boundary(512)].to_owned(),
                ),
            };
            // A published output must always be reported as successful. Its
            // earlier Publishing marker is fail-closed if this receipt fails.
            let _ = ticket.record(event);
        }
    }
}

pub(in crate::files) fn restored() -> Vec<Restored> {
    let Some(storage) = STORAGE.get() else {
        return Vec::new();
    };
    scan(storage)
}

fn scan(storage: &Path) -> Vec<Restored> {
    let mut items = crate::copy_log::scan(storage)
        .into_iter()
        .filter_map(|(log, plan, events)| restore(log, &plan, events))
        .collect::<Vec<_>>();
    items.sort_by_key(|batch| batch.time);
    items
}

// No disk lookups of sources, removable drives or destinations during startup.
// Verification happens on review and again at the actual point of use.
fn restore(mut log: Log, plan: &[u8], events: Vec<Vec<u8>>) -> Option<Restored> {
    let manifest: Manifest<Vec<Input>> = serde_json::from_slice(plan).ok()?;
    if manifest.version != 1 || !Recovery::fits(&manifest.inputs) {
        return None;
    }
    let total = manifest.inputs.len();
    let mut states = (0..total).map(|_| State::Pending).collect::<Vec<_>>();
    for data in events {
        let event: Event = serde_json::from_slice(&data).ok()?;
        let (id, next) = match event {
            Event::Closed => {
                let _ = log.remove();
                return None;
            }
            Event::Publishing(id) => (id, State::Publishing),
            Event::Copied(id) => (id, State::Copied),
            Event::Failed(id, message) => (id, State::Failed(message)),
        };
        let state = states.get_mut(id.checked_sub(1)?)?;
        if matches!(state, State::Copied)
            || matches!(next, State::Copied) && !matches!(state, State::Publishing)
            || matches!(next, State::Publishing) && matches!(state, State::Publishing)
        {
            return None;
        }
        *state = next;
    }
    let mut remaining = Vec::new();
    for (index, (source, state)) in manifest.inputs.into_iter().zip(states).enumerate() {
        let (reason, retryable) = match state {
            State::Copied => continue,
            State::Pending => (t("复制中断，尚未完成。", "Interrupted before completion.").into(), true),
            State::Publishing => (t(
                "写入时中断，完成状态不明。请核对目标目录，以免重复复制。",
                "Interrupted during the final rename. Check the destination to avoid a duplicate.",
            ).into(), false),
            State::Failed(reason) => (reason, true),
        };
        remaining.push(Pending {
            id: index + 1,
            source,
            reason,
            retryable,
        });
    }
    if remaining.is_empty() {
        let _ = log.remove();
        return None;
    }
    let first = remaining[0].source.path.to_str()?.to_owned();
    Some(Restored {
        time: manifest.time,
        first,
        target: manifest.destination.to_str()?.to_owned(),
        total,
        completed: total - remaining.len(),
        recovery: Recovery::resume(
            manifest.destination,
            manifest.directory,
            remaining,
            Ticket::hold(log),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Running, prepare};
    use super::*;
    use serde_json::json;
    use std::fs;
    use tempfile::TempDir;

    struct Scene {
        store: PathBuf,
        dir: Directory,
        inputs: Vec<Input>,
        // Windows cannot remove the output folder while dir.anchor is live.
        // Fields drop in declaration order, so release that handle first.
        root: TempDir,
    }

    impl Scene {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let store = root.path().join("storage");
            let target = root.path().join("out");
            fs::create_dir(&store).unwrap();
            fs::create_dir(&target).unwrap();
            let paths = ["a.txt", "b.txt", "图像 🚢.txt"].map(|n| root.path().join(n));
            for (i, path) in paths.iter().enumerate() {
                fs::write(path, format!("file {i}")).unwrap();
            }
            let mut dir = Directory::open(&target).unwrap();
            let task = Running::start(paths.len());
            let inputs =
                prepare(&paths.each_ref().map(|p| p.as_path()), &mut dir, &task.0).unwrap();
            Self {
                root,
                store,
                dir,
                inputs,
            }
        }
        fn start(&self) -> Ticket {
            Ticket::create(&self.store, &self.dir, &self.inputs).unwrap()
        }
    }

    #[test]
    fn interrupted_final_rename_is_never_a_retry_candidate() {
        let mut scene = Scene::new();
        let task = Running::start(3);
        let lease = scene.start();
        let first = Slot {
            ticket: Some(&lease),
            id: 1,
        };
        let output = scene.inputs[0]
            .dispatch(&mut scene.dir, &task.0, first)
            .unwrap();
        Slot {
            ticket: Some(&lease),
            id: 2,
        }
        .publishing()
        .unwrap();
        assert!(scan(&scene.store).is_empty());
        drop(lease);
        let mut recovered = scan(&scene.store).pop().unwrap();
        assert!(scan(&scene.store).is_empty());
        assert_eq!((recovered.total, recovered.completed), (3, 1));
        let view = recovered.recovery.view(1, 3, 1);
        assert_eq!(view["items"][0]["id"], 2);
        assert_eq!(view["items"][0]["retryable"], false);
        assert_eq!(view["items"][1]["retryable"], true);
        let request = |id| json!({"id":1,"revision":view["revision"],"ids":[id]});
        assert!(recovered.recovery.retry(&request(1)).is_err());
        assert!(recovered.recovery.retry(&request(2)).is_err());
        assert_eq!(recovered.recovery.retry(&request(3)).unwrap().copied, 1);
        drop(recovered);
        let remaining = scan(&scene.store).pop().unwrap();
        assert_eq!(remaining.completed, 2);
        remaining.recovery.discard().unwrap();
        drop(remaining);
        assert_eq!(fs::read_to_string(output).unwrap(), "file 0");
        assert_eq!(fs::read_dir(&scene.dir.path).unwrap().count(), 2);
        assert!(scan(&scene.store).is_empty());
    }

    #[test]
    fn restored_sources_still_require_the_same_identity_and_revision() {
        let scene = Scene::new();
        let ticket = scene.start();
        ticket.record(Event::Failed(1, "held".into())).unwrap();
        drop(ticket);
        let mut first = scan(&scene.store).pop().unwrap().recovery;
        let view = first.view(1, 3, 0);
        assert_eq!(view["items"][0]["reason"], "held");
        assert_eq!(view["persisted"], true);
        assert_eq!(view["restored"], true);
        let stale = json!({"id":1,"revision":view["revision"]});
        assert!(first.retry(&json!({"id":1,"revision":1})).is_err());
        drop(first);
        let mut again = scan(&scene.store).pop().unwrap().recovery;
        assert!(again.retry(&stale).is_err());
        let path = &scene.inputs[0].path;
        fs::rename(path, scene.root.path().join("kept")).unwrap();
        fs::write(path, "file 0").unwrap();
        let request = json!({"id":1,"revision":again.view(1,3,0)["revision"]});
        let attempt = again.retry(&request).unwrap();
        assert_eq!(attempt.copied, 2);
        assert!(!scene.dir.path.join("a.txt").exists());
        assert_eq!(fs::read_dir(&scene.dir.path).unwrap().count(), 2);
        again.discard().unwrap();
        drop(again);
        assert!(scan(&scene.store).is_empty());
    }

    #[test]
    fn logs_with_final_receipts_close_without_reopening_any_destination() {
        let scene = Scene::new();
        let ticket = scene.start();
        for id in 1..=3 {
            ticket.record(Event::Publishing(id)).unwrap();
            ticket.record(Event::Copied(id)).unwrap();
        }
        drop(ticket);
        assert!(scan(&scene.store).is_empty());
        assert_eq!(fs::read_dir(&scene.store).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&scene.dir.path).unwrap().count(), 0);
        let many = vec![scene.inputs[0].clone(); 501];
        assert!(Ticket::create(&scene.store, &scene.dir, &many).is_none());
        assert_eq!(fs::read_dir(&scene.store).unwrap().count(), 0);
    }
}
