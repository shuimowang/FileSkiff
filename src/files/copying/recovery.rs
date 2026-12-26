//! Verified recovery for staged copies. No source or destination path
//! comes from a retry request. Only recorded, uncommitted inputs remain here.
use super::{
    Directory, Input, READ_WRITE, Running,
    checkpoint::{Pending, Slot, Ticket},
    summary,
};
use crate::{
    files::{identity, path_key},
    i18n::t,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_DELETE;

const MAX_ITEMS: usize = 500;
const MAX_BYTES: usize = 1024 * 1024;
const REASON_BYTES: usize = 512;

fn stale() -> String {
    t(
        "操作记录已变化，请刷新后重试。",
        "History changed. Refresh and try again.",
    )
    .into()
}
fn destination_changed() -> String {
    t(
        "目标文件夹已变化或不可用，请重新选择。",
        "The destination folder changed or is unavailable. Select it again.",
    )
    .into()
}
fn short(mut reason: String) -> String {
    reason.truncate(reason.floor_char_boundary(REASON_BYTES));
    reason.shrink_to_fit();
    reason
}

impl Input {
    // Metadata-only reads still work for most files held open for writing.
    // Recheck again after taking the read lock in Input::copy.
    fn validate(&self) -> Result<(), String> {
        let _parent = self.guard_parent()?;
        let source =
            identity::open(&self.path, 0, READ_WRITE | FILE_SHARE_DELETE).map_err(|e| {
                if e.kind() == io::ErrorKind::NotFound {
                    t(
                        "原位置找不到此项目。",
                        "The item is missing from its original location.",
                    )
                    .to_owned()
                } else {
                    e.to_string()
                }
            })?;
        self.verify(&source)
    }
}

#[derive(Clone)]
struct Failure {
    id: usize,
    source: Input,
    reason: String,
    retryable: bool,
}
impl Failure {
    fn recheck(&mut self) {
        if self.retryable
            && let Err(reason) = self.source.validate()
        {
            self.reason = short(reason);
            self.retryable = false;
        }
    }
}

#[derive(Clone)]
pub(in crate::files) struct Recovery {
    destination: PathBuf,
    identity: identity::Identity,
    revision: u64,
    ticket: Option<Ticket>,
    restored: bool,
    items: Vec<Failure>,
    omitted: usize,
    bytes: usize,
}

pub(in crate::files) struct Attempt {
    pub(in crate::files) copied: usize,
    pub(in crate::files) cancelled: bool,
    pub(in crate::files) output: Option<String>,
}

impl Recovery {
    pub(super) fn new(dir: &Directory, inputs: &[Input]) -> Self {
        Self {
            ticket: Ticket::start(dir, inputs),
            restored: false,
            destination: dir.path.clone(),
            identity: dir.identity,
            revision: 1,
            items: Vec::new(),
            omitted: 0,
            bytes: 0,
        }
    }

    fn cost(source: &Input) -> usize {
        source.path.as_os_str().len() * 2 + size_of::<Failure>() + REASON_BYTES
    }

    pub(super) fn fits(inputs: &[Input]) -> bool {
        !inputs.is_empty()
            && inputs.len() <= MAX_ITEMS
            && inputs.iter().map(Self::cost).sum::<usize>() <= MAX_BYTES
    }

    pub(super) fn resume(
        destination: PathBuf,
        identity: identity::Identity,
        pending: Vec<Pending>,
        ticket: Ticket,
    ) -> Self {
        let bytes = pending.iter().map(|p| Self::cost(&p.source)).sum();
        let items = pending
            .into_iter()
            .map(|row| Failure {
                id: row.id,
                source: row.source,
                reason: row.reason,
                retryable: row.retryable,
            })
            .collect();
        Self {
            destination,
            identity,
            items,
            bytes,
            omitted: 0,
            ticket: Some(ticket),
            restored: true,
            // Reopened reviews must not accept a previous window's revision.
            revision: getrandom::u64().unwrap_or(0) % (1u64 << 48) + 2,
        }
    }

    pub(super) fn slot(&self, id: usize) -> Slot<'_> {
        Slot {
            ticket: self.ticket.as_ref(),
            id,
        }
    }

    pub(in crate::files) fn first_pending(&self) -> Option<&str> {
        self.items.first()?.source.path.to_str()
    }

    pub(in crate::files) fn persisted(&self) -> bool {
        self.ticket.as_ref().is_some_and(Ticket::active)
    }

    pub(in crate::files) fn discard(&self) -> Result<(), String> {
        if let Some(ticket) = &self.ticket {
            ticket.discard()?;
        }
        Ok(())
    }

    pub(super) fn record(&mut self, id: usize, source: Input, reason: String) {
        // Bound both history memory and the size of a single UI response.
        let expense = Self::cost(&source);
        if self.items.len() >= MAX_ITEMS || self.bytes + expense > MAX_BYTES {
            self.omitted += 1;
            return;
        }
        self.bytes += expense;
        let mut failure = Failure {
            id,
            source,
            reason: short(reason),
            retryable: true,
        };
        failure.recheck();
        self.items.push(failure);
    }

    pub(in crate::files) fn trim(&mut self, remaining: &mut usize) {
        // Disk-backed tasks have separate per-log and log-count limits.
        if self.ticket.is_some() {
            return;
        }
        if self.bytes > *remaining {
            self.omitted += self.items.len();
            self.items = Vec::new();
            self.bytes = 0;
        }
        *remaining -= self.bytes;
    }

    fn reopen(&self) -> Result<Directory, String> {
        if !identity::local(&self.destination) {
            return Err(destination_changed());
        }
        Directory::open(&self.destination)
            .filter(|dir| dir.identity == self.identity)
            .ok_or_else(destination_changed)
    }

    pub(in crate::files) fn check(&mut self) {
        let available = self.reopen().is_ok();
        for row in &mut self.items {
            if available {
                row.recheck();
            } else {
                row.reason = destination_changed();
                row.retryable = false;
            }
        }
    }

    pub(in crate::files) fn message(&self, done: usize, total: usize) -> String {
        let reason = self
            .items
            .first()
            .map(|row| {
                let name = row
                    .source
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                format!("{name} · {}", row.reason)
            })
            .unwrap_or_default();
        summary(done, total, &reason)
    }

    pub(in crate::files) fn view(&self, id: u64, total: usize, completed: usize) -> Value {
        let items = self
            .items
            .iter()
            .map(|row| {
                json!({
                    "id":row.id,"path":row.source.path,"reason":row.reason,"retryable":row.retryable
                })
            })
            .collect::<Vec<_>>();
        json!({
            "id":id,"revision":self.revision,"destination":self.destination,
            "persisted":self.persisted(),"restored":self.restored,
            "total":total,"completed":completed,"failed":total-completed,"omitted":self.omitted,"items":items
        })
    }

    fn selection(&self, args: &Value) -> Result<HashSet<usize>, String> {
        if args["revision"].as_u64() != Some(self.revision)
            || args.as_object().is_none_or(|obj| {
                obj.keys()
                    .any(|k| !matches!(k.as_str(), "id" | "revision" | "ids"))
            })
        {
            return Err(stale());
        }
        let eligible: HashSet<_> = self
            .items
            .iter()
            .filter(|r| r.retryable)
            .map(|r| r.id)
            .collect();
        if eligible.is_empty() {
            return Err(stale());
        }
        let Some(ids) = args.get("ids") else {
            return Ok(eligible);
        };
        let ids = ids
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= eligible.len())
            .ok_or_else(stale)?;
        let mut selected = HashSet::new();
        for value in ids {
            let id = value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(stale)?;
            if !eligible.contains(&id) || !selected.insert(id) {
                return Err(stale());
            }
        }
        Ok(selected)
    }

    pub(in crate::files) fn retry(&mut self, args: &Value) -> Result<Attempt, String> {
        let selected = self.selection(args)?;
        let mut dir = self.reopen()?;
        let running = Running::start();
        let task = &running.0;
        let mut total = 0u64;
        for item in &self.items {
            let name = item.source.path.file_name().ok_or_else(stale)?;
            dir.reserved.insert(path_key(Path::new(name)));
            if selected.contains(&item.id) {
                total += item.source.len;
            }
        }
        if let Some(control) = &task.control {
            control.copy_size(total);
        }
        self.revision += 1;
        let mut attempt = Attempt {
            copied: 0,
            cancelled: false,
            output: None,
        };
        let mut position = 0;
        // From here on, return a receipt even for partial failure. A success
        // disappears from this record permanently before any subsequent retry.
        let ticket = self.ticket.as_ref();
        self.items.retain_mut(|row| {
            if !selected.contains(&row.id) || attempt.cancelled {
                return true;
            }
            if task.check().is_err() {
                attempt.cancelled = true;
                return true;
            }
            position += 1;
            task.begin_item(&row.source.path, position, attempt.copied);
            row.recheck();
            if !row.retryable {
                return true;
            }
            match row
                .source
                .dispatch(&mut dir, task, Slot { ticket, id: row.id })
            {
                Ok(path) => {
                    attempt.copied += 1;
                    if let Some(control) = &task.control {
                        control.committed(attempt.copied, row.source.len);
                    }
                    attempt.output = Some(path.to_string_lossy().into_owned());
                    false
                }
                Err(reason) => {
                    attempt.cancelled = task.check().is_err();
                    if !attempt.cancelled {
                        row.reason = short(reason);
                        row.recheck();
                    }
                    true
                }
            }
        });
        self.bytes = self.items.iter().map(|row| Self::cost(&row.source)).sum();
        if self.items.is_empty() {
            let _ = self.discard();
        }
        Ok(attempt)
    }
}
