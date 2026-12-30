//! One serial queue per native workspace. Operations own their input snapshot,
//! not a pane. Closing a tab never aborts a transfer or redirects its output.
use super::{
    view::{Palette, action, bytes, glyph, icon_button},
    *,
};
use crate::archive;
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};
use std::{collections::VecDeque, time::Instant};
mod identity;
mod panel;
mod prepare;

const HISTORY: usize = 40;
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Copy,
    Move,
    Pack,
    Extract,
}
impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Copy => t("复制", "Copy"),
            Self::Move => t("移动", "Move"),
            Self::Pack => t("压缩", "Archive"),
            Self::Extract => t("解压", "Extract"),
        }
    }
    fn icon(self) -> &'static str {
        match self {
            Self::Copy => "\u{e8c8}",
            Self::Move => "\u{e8de}",
            Self::Pack => "\u{e7b8}",
            Self::Extract => "\u{e896}",
        }
    }
}

type Outcome = Result<(Vec<String>, String), String>;
type Operation = Box<dyn FnOnce() -> Outcome + Send>;
pub(super) enum Event {
    Attention,
    Close,
    ReviewCopy(u64),
    Completed {
        id: usize,
        outputs: Vec<String>,
        message: String,
        warn: bool,
    },
    Location(String, Vec<String>),
}
impl EventEmitter<Event> for Center {}

enum Controller {
    Files(Arc<files::TransferControl>),
    Archive(Arc<archive::Activity>),
}
impl Controller {
    fn state(&self) -> Value {
        match self {
            Self::Files(c) => c.status(),
            Self::Archive(c) => c.status(),
        }
    }
    fn pause(&self, paused: bool) {
        match self {
            Self::Files(c) => {
                c.pause(paused);
            }
            Self::Archive(c) => c.pause(paused),
        }
    }
    fn cancel(&self) {
        match self {
            Self::Files(c) => {
                c.cancel();
            }
            Self::Archive(c) => c.cancel(),
        }
    }
}
#[derive(Clone)]
struct Info {
    id: usize,
    kind: Kind,
    source: String,
    dest: String,
    count: usize,
}
struct Work {
    info: Info,
    control: Controller,
    call: Option<Operation>,
    check: Option<Arc<prepare::Check>>,
}
pub(super) struct Ticket(Work, Arc<[String]>);
impl Ticket {
    fn new(
        kind: Kind,
        paths: Arc<[String]>,
        dest: String,
        control: Controller,
        call: Operation,
    ) -> Self {
        Self(
            Work {
                info: Info {
                    id: 0,
                    kind,
                    source: paths.first().cloned().unwrap_or_default(),
                    count: paths.len(),
                    dest,
                },
                control,
                call: Some(call),
                check: None,
            },
            paths,
        )
    }
    pub(super) fn transfer(
        paths: Arc<[String]>,
        dest: String,
        moving: bool,
        operation: impl FnOnce(&[String], &str) -> Result<Vec<String>, String> + Send + 'static,
    ) -> Self {
        let control = Arc::new(files::TransferControl::new());
        let worker = control.clone();
        let inputs = paths.clone();
        let target = dest.clone();
        let run = Box::new(move || {
            worker
                .run(move || operation(&inputs, &target))
                .map(|v| (v, String::new()))
        });
        Self::new(
            if moving { Kind::Move } else { Kind::Copy },
            paths,
            dest,
            Controller::Files(control),
            run,
        )
    }
    // Retry only a controller-verified journal revision. The task center owns
    // the transfer control so pause, cancel and window-close checks still apply.
    pub(super) fn retry_copy(paths: &[String], dest: String, request: Value) -> Self {
        let control = Arc::new(files::TransferControl::new());
        let worker = control.clone();
        let requested = paths.len() as u64;
        let run = Box::new(move || {
            let mut message = String::new();
            let outputs=worker.run(||{
                let receipt=files::copy_retry(&request)?;
                if receipt["cancelled"]==true{return Err(t("已取消","Cancelled").into())}
                let copied=receipt["copied"].as_u64().unwrap_or(0);
                if copied<requested {
                    message=crate::i18n::fmt!("已重试 {requested} 项，成功 {copied} 项。请在操作记录查看详情。","Copied {copied} of {requested} retried items. See file history for details.";requested,copied);
                    if copied==0{return Err(std::mem::take(&mut message))}
                }
                // Recovery may choose a numbered target. Never guess its path.
                Ok(vec![])
            })?;
            Ok((outputs, message))
        });
        Self::new(
            Kind::Copy,
            paths.into(),
            dest,
            Controller::Files(control),
            run,
        )
    }
    pub(super) fn archive(
        paths: &[String],
        dest: String,
        extract: bool,
        operation: impl FnOnce(Arc<archive::Activity>) -> Outcome + Send + 'static,
    ) -> Self {
        let progress = Arc::new(archive::Activity::default());
        let worker = progress.clone();
        Self::new(
            if extract { Kind::Extract } else { Kind::Pack },
            paths.into(),
            dest,
            Controller::Archive(progress),
            Box::new(move || operation(worker)),
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ResultKind {
    Complete,
    Partial,
    Cancelled,
    Failed,
}
impl ResultKind {
    fn label(self) -> &'static str {
        match self {
            Self::Complete => t("已完成", "Completed"),
            Self::Partial => t("部分完成或跳过", "Partial or skipped"),
            Self::Cancelled => t("已取消", "Cancelled"),
            Self::Failed => t("失败", "Failed"),
        }
    }
}
// The history is bounded and may be cleared while the queue is running.
// Accumulate only counts so a final success cannot mask an earlier failure.
#[derive(Default)]
struct Batch {
    counts: [usize; 4],
}
impl Batch {
    fn record(&mut self, kind: ResultKind) {
        self.counts[kind as usize] += 1;
    }
    fn summary(&self) -> Option<(String, bool)> {
        use ResultKind::*;
        if self.counts.iter().sum::<usize>() <= 1 {
            return None;
        }
        let mut messages = vec![t("任务", "Tasks").to_owned()];
        for kind in [Failed, Partial, Cancelled, Complete] {
            let n = self.counts[kind as usize];
            if n > 0 {
                messages.push(format!("{} {n}", kind.label()));
            }
        }
        Some((
            messages.join(" · "),
            self.counts[Failed as usize] + self.counts[Partial as usize] > 0,
        ))
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Active,
    History,
    Failed,
}
impl Section {
    fn shows(self, outcome: ResultKind) -> bool {
        self == Self::History || (self == Self::Failed && outcome == ResultKind::Failed)
    }
}

struct Receipt {
    recovery: Option<u64>,
    info: Info,
    outcome: ResultKind,
    detail: String,
    outputs: Vec<String>,
    took: Duration,
}
struct Running {
    job: Work,
    start: Instant,
    snapshot: Value,
    meter: progress::Meter,
    hidden: bool,
    all: bool,
    stopped: bool,
}
fn number(v: &Value, key: &str) -> u64 {
    v[key].as_u64().unwrap_or(0)
}
fn processed(v: &Value) -> u64 {
    number(v, "copied").saturating_add(number(v, "transferred"))
}
fn fraction(v: &Value) -> Option<f32> {
    let (done, total) = (processed(v), number(v, "total"));
    let groups = number(v, "groups");
    let f = if groups > 1 {
        let prior = number(v, "published") as f64;
        let current = number(v, "groupDone") as f64 / number(v, "groupTotal").max(1) as f64;
        (prior + current.min(1.)) / groups as f64
    } else if total > 0 {
        done as f64 / total as f64
    } else if number(v, "count") > 1 && number(v, "count") > number(v, "skipped") {
        number(v, "completed") as f64 / (number(v, "count") - number(v, "skipped")) as f64
    } else {
        return None;
    };
    Some(f.clamp(0., 1.) as f32)
}

fn blocked(v: &Value) -> bool {
    v["conflict"].is_object() || v["paused"] == true || v["cancelled"] == true
}
impl Running {
    fn update(&mut self) -> bool {
        let v = self.job.control.state();
        let conflict = v["conflict"].is_object() && self.snapshot["conflict"] != v["conflict"];
        self.meter.record(
            number(&v, "completed"),
            processed(&v),
            blocked(&v) || self.stopped,
        );
        self.snapshot = v;
        if conflict {
            self.all = false;
        }
        conflict
    }
}

pub(super) struct Center {
    has_journal: bool,
    serial: usize,
    waiting: VecDeque<Work>,
    running: Option<Running>,
    history: VecDeque<Receipt>,
    batch: Batch,
    section: Section,
    last_seen_failure: usize,
    closing: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    dark: bool,
}
impl Center {
    pub(super) fn new(dark: bool, has_journal: bool, cx: &mut Context<Self>) -> Self {
        Self {
            has_journal,
            serial: 0,
            waiting: VecDeque::new(),
            running: None,
            history: VecDeque::new(),
            batch: Batch::default(),
            section: Section::Active,
            last_seen_failure: 0,
            closing: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            dark,
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.running.is_some() || !self.waiting.is_empty()
    }
    pub(super) fn latest_job(&self) -> usize {
        self.serial
    }
    fn unseen_failures(&self) -> usize {
        self.history
            .iter()
            .filter(|entry| {
                entry.info.id > self.last_seen_failure && entry.outcome == ResultKind::Failed
            })
            .count()
    }
    fn show(&mut self, section: Section) {
        self.section = section;
        self.scroll = ScrollHandle::new();
        if section == Section::Failed {
            // A queued job can fail later. Only acknowledge completed jobs.
            self.last_seen_failure = self
                .history
                .iter()
                .filter(|entry| entry.outcome == ResultKind::Failed)
                .map(|entry| entry.info.id)
                .max()
                .unwrap_or(self.last_seen_failure);
        }
    }
    pub(super) fn open(
        &mut self,
        closing: bool,
        dark: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(w, cx);
        if let Some(job) = &mut self.running {
            job.hidden = true;
        }
        self.dark = dark;
        let section = if self.busy() || self.history.is_empty() {
            Section::Active
        } else if self.unseen_failures() > 0 {
            Section::Failed
        } else {
            Section::History
        };
        self.show(section);
        self.closing = closing;
        cx.notify();
    }
    pub(super) fn enqueue(&mut self, ticket: Ticket, cx: &mut Context<Self>) {
        let Ticket(mut job, paths) = ticket;
        if self.running.is_some() {
            // Take this snapshot at enqueue time. A directory may have been
            // renamed or a different file put at the same path while the
            // previous task waited for a conflict decision.
            let run = job.call.take().expect("enqueued operation");
            let (check, guarded, read) = prepare::prepare(paths, job.info.dest.clone(), run);
            job.call = Some(guarded);
            job.check = Some(check);
            cx.background_spawn(read).detach();
        } else {
            self.batch = Batch::default();
        }
        self.serial += 1;
        job.info.id = self.serial;
        self.waiting.push_back(job);
        self.section = Section::Active;
        self.launch(cx);
        cx.notify();
    }
    fn launch(&mut self, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let Some(mut job) = self.waiting.pop_front() else {
            return;
        };
        let call = job.call.take().expect("pending job");
        let id = job.info.id;
        let now = Instant::now();
        self.running = Some(Running {
            job,
            start: now,
            snapshot: Value::Null,
            meter: progress::Meter::default(),
            hidden: false,
            all: false,
            stopped: false,
        });
        let (tx, rx) = async_channel::bounded(1);
        // Waiting for a conflict decision or pausing compression must not
        // exhaust the pool used for navigation, previews, or search.
        let worker = std::thread::Builder::new()
            .name("fileskiff-operation".into())
            .spawn(move || {
                let _ = tx.send_blocking(call());
            });
        if let Err(e) = worker {
            self.finish(Err(e.to_string()), cx);
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await.unwrap_or_else(|_| {
                Err(t("文件任务意外中断。", "File task interrupted unexpectedly.").to_owned())
            });
            let _ = this.update(cx, |s, cx| s.finish(result, cx));
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if !this
                    .update(cx, |s, cx| {
                        let Some(r) = s.running.as_mut().filter(|r| r.job.info.id == id) else {
                            return false;
                        };
                        // Pausing and resolving a conflict notify immediately in
                        // change(). Don't invalidate the whole workspace while idle.
                        if blocked(&r.snapshot) && !r.stopped {
                            return true;
                        }
                        if r.update() {
                            s.show(Section::Active);
                            cx.emit(Event::Attention);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn finish(&mut self, result: Outcome, cx: &mut Context<Self>) {
        let Some(mut r) = self.running.take() else {
            return;
        };
        r.update();
        let skip = number(&r.snapshot, "skipped");
        let n = number(&r.snapshot, "published").max(number(&r.snapshot, "completed"));
        let cancelled = r.stopped || r.snapshot["cancelled"] == true;
        let (outcome, detail, mut outputs) = match result {
            Ok((outputs, warning)) => {
                let partial = skip > 0 || !warning.is_empty();
                let note = if skip > 0 {
                    let count = outputs.len();
                    crate::i18n::fmt!("完成 {count} 项，跳过 {skip} 项","Completed {count}, skipped {skip}";count,skip)
                } else if warning.is_empty() {
                    t("已完成", "Completed").into()
                } else {
                    warning
                };
                (
                    if partial {
                        ResultKind::Partial
                    } else {
                        ResultKind::Complete
                    },
                    note,
                    outputs,
                )
            }
            Err(e) => {
                let state = if cancelled {
                    ResultKind::Cancelled
                } else {
                    ResultKind::Failed
                };
                let mut detail = if cancelled {
                    t("已取消", "Cancelled").to_owned()
                } else {
                    e
                };
                if n > 0 {
                    detail.push_str(&crate::i18n::fmt!(" · 已保留 {n} 个完成项"," · Kept {n} completed items";n));
                }
                (state, detail, vec![])
            }
        };
        let warn = matches!(outcome, ResultKind::Failed | ResultKind::Partial);
        let mut message = format!("{} · {}", r.job.info.kind.title(), detail);
        if outcome == ResultKind::Complete
            && r.job.info.kind == Kind::Copy
            && number(&r.snapshot, "copied") > 0
        {
            message.push_str(&format!(" · {}", bytes(number(&r.snapshot, "copied"))));
        }
        // A session history entry only needs a few paths for locating the
        // result. Never retain the closure, password or full source list.
        let locate = outputs.iter().take(32).cloned().collect();
        let id = r.job.info.id;
        outputs.truncate(2048);
        let recovery = match &r.job.control {
            Controller::Files(control) if self.has_journal && warn && !cancelled => {
                control.recovery()
            }
            _ => None,
        };
        self.remember(Receipt {
            recovery,
            info: r.job.info,
            outcome,
            detail,
            outputs: locate,
            took: r.start.elapsed(),
        });
        let (message, warn) = if self.waiting.is_empty() {
            self.batch.summary().unwrap_or((message, warn))
        } else {
            (message, warn)
        };
        cx.emit(Event::Completed {
            id,
            outputs,
            message,
            warn,
        });
        self.launch(cx);
        if self.section == Section::Failed
            && !self.history.iter().any(|x| x.outcome == ResultKind::Failed)
        {
            self.show(Section::History);
        }
        if !self.busy() {
            if self.section == Section::Active {
                self.show(Section::History);
            }
            self.closing = false;
        }
        cx.notify();
    }
    fn remember(&mut self, receipt: Receipt) {
        self.batch.record(receipt.outcome);
        self.history.push_front(receipt);
        self.history.truncate(HISTORY);
    }
    fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.waiting.iter().position(|v| v.info.id == id)
            && let Some(job) = self.waiting.remove(i)
        {
            if let Some(check) = &job.check {
                check.cancel();
            }
            self.remember(Receipt {
                recovery: None,
                info: job.info,
                outcome: ResultKind::Cancelled,
                detail: t("已从队列移除", "Removed from queue").into(),
                outputs: vec![],
                took: Duration::ZERO,
            });
            cx.notify();
        }
    }
    fn change(&mut self, id: usize, what: &str, cx: &mut Context<Self>) {
        let Some(r) = self.running.as_mut().filter(|v| v.job.info.id == id) else {
            return;
        };
        let v = &r.snapshot;
        match what {
            "pause" if v["canPause"] == true => r.job.control.pause(v["paused"] != true),
            "cancel" if v["canCancel"] == true => {
                r.stopped = true;
                r.job.control.cancel();
                if let Some(check) = &r.job.check {
                    check.cancel();
                }
            }
            "all" => r.all = !r.all,
            "keep" | "skip" if v["conflict"].is_object() => {
                if let Controller::Files(c) = &r.job.control {
                    c.resolve(what, r.all);
                }
            }
            _ => return,
        }
        r.update();
        cx.notify();
    }
    fn can_pause(&self) -> Option<usize> {
        self.running
            .as_ref()
            .filter(|r| {
                self.section == Section::Active
                    && !r.stopped
                    && !r.snapshot["conflict"].is_object()
                    && r.snapshot["canPause"] == true
            })
            .map(|r| r.job.info.id)
    }
    pub(super) fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let mods = e.keystroke.modifiers;
        if e.keystroke.key == "space"
            && !mods.control
            && !mods.alt
            && !mods.shift
            && !mods.platform
            && let Some(id) = self.can_pause()
        {
            if !e.is_held {
                self.change(id, "pause", cx);
            }
            return;
        }
        let Some(event) = crate::native_picker::keys::route(e, cx, |scope, key| {
            scope == crate::native_picker::keys::Scope::Main && key == "F12"
        }) else {
            return;
        };
        let e = event.as_ref();
        if !e.is_held && matches!(e.keystroke.key.as_str(), "escape" | "f12") {
            cx.emit(Event::Close);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ResultKind, Section, fraction, json, processed};
    #[test]
    fn queue_summary_preserves_failure_even_after_history_would_have_rotated() {
        let mut batch = super::Batch::default();
        batch.record(ResultKind::Failed);
        assert!(batch.summary().is_none());
        for _ in 0..42 {
            batch.record(ResultKind::Complete);
        }
        let (summary, warn) = batch.summary().unwrap();
        assert!(warn && summary.contains(ResultKind::Failed.label()) && summary.contains("42"));
        let mut next = super::Batch::default();
        next.record(ResultKind::Cancelled);
        next.record(ResultKind::Complete);
        assert!(!next.summary().unwrap().1);
    }
    #[test]
    fn failures_exclude_deliberate_skips_and_cancelled_tasks() {
        for outcome in [
            ResultKind::Partial,
            ResultKind::Complete,
            ResultKind::Cancelled,
            ResultKind::Failed,
        ] {
            assert!(Section::History.shows(outcome));
            assert!(!Section::Active.shows(outcome));
            assert_eq!(
                Section::Failed.shows(outcome),
                outcome == ResultKind::Failed
            );
        }
    }
    #[test]
    fn progress_resists_overruns_and_has_no_fake_totals() {
        assert_eq!(fraction(&json!({"total":0})), None);
        assert_eq!(
            fraction(&json!({"count":3,"completed":1,"skipped":1})),
            Some(0.5)
        );
        assert_eq!(
            fraction(&json!({"count":3,"completed":0,"skipped":3})),
            None
        );
        assert_eq!(fraction(&json!({"copied":10,"total":8})), Some(1.));
        assert_eq!(
            fraction(&json!({"groups":2,"groupDone":30,"groupTotal":60,"published":1})),
            Some(0.75)
        );
        assert_eq!(processed(&json!({"copied":3,"transferred":7})), 10);
    }
}
