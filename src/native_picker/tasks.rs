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
    Completed {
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
}
pub(super) struct Ticket(Work, Vec<String>);
impl Ticket {
    fn new(
        kind: Kind,
        paths: &[String],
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
            },
            paths.to_vec(),
        )
    }
    pub(super) fn transfer(
        paths: &[String],
        dest: String,
        moving: bool,
        operation: impl FnOnce() -> Result<Vec<String>, String> + Send + 'static,
    ) -> Self {
        let control = Arc::new(files::TransferControl::new());
        let worker = control.clone();
        let run = Box::new(move || worker.run(operation).map(|v| (v, String::new())));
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
        Self::new(Kind::Copy, paths, dest, Controller::Files(control), run)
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
            paths,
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
struct Receipt {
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
    sample: (Instant, u64),
    speed: f64,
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
    } else if number(v, "count") > 1 {
        number(v, "completed") as f64 / number(v, "count") as f64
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
        let bytes = processed(&v);
        let elapsed = self.sample.0.elapsed().as_secs_f64();
        if blocked(&v) || blocked(&self.snapshot) || bytes < self.sample.1 {
            self.speed = 0.;
            self.sample = (Instant::now(), bytes);
        } else if elapsed >= 0.45 {
            let speed = (bytes - self.sample.1) as f64 / elapsed;
            self.speed = if self.speed == 0. || speed == 0. {
                speed
            } else {
                self.speed * 0.55 + speed * 0.45
            };
            self.sample = (Instant::now(), bytes);
        }
        self.snapshot = v;
        if conflict {
            self.all = false;
        }
        conflict
    }
}

pub(super) struct Center {
    serial: usize,
    waiting: VecDeque<Work>,
    running: Option<Running>,
    history: VecDeque<Receipt>,
    finished: bool,
    closing: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    dark: bool,
}
impl Center {
    pub(super) fn new(dark: bool, cx: &mut Context<Self>) -> Self {
        Self {
            serial: 0,
            waiting: VecDeque::new(),
            running: None,
            history: VecDeque::new(),
            finished: false,
            closing: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            dark,
        }
    }
    pub(super) fn busy(&self) -> bool {
        self.running.is_some() || !self.waiting.is_empty()
    }
    pub(super) fn open(
        &mut self,
        closing: bool,
        dark: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(w, cx);
        self.dark = dark;
        self.finished = !self.busy() && !self.history.is_empty();
        self.closing = closing;
        self.scroll = ScrollHandle::new();
        cx.notify();
    }
    pub(super) fn enqueue(&mut self, ticket: Ticket, cx: &mut Context<Self>) {
        let Ticket(mut job, paths) = ticket;
        if self.running.is_some() {
            // Take this snapshot at enqueue time. A directory may have been
            // renamed or a different file put at the same path while the
            // previous task waited for a conflict decision.
            let destination = job.info.dest.clone();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            cx.background_spawn(async move {
                let _ = tx.send(identity::Snapshot::capture(&paths, &destination));
            })
            .detach();
            let call = job.call.take().expect("enqueued operation");
            job.call = Some(Box::new(move || {
                let snapshot = rx.recv().map_err(|_| {
                    t("文件任务意外中断。", "File task interrupted unexpectedly.").to_owned()
                })??;
                snapshot.verify()?;
                call()
            }));
        }
        self.serial += 1;
        job.info.id = self.serial;
        self.waiting.push_back(job);
        self.finished = false;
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
            sample: (now, 0),
            speed: 0.,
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
                    .timer(Duration::from_millis(150))
                    .await;
                if !this
                    .update(cx, |s, cx| {
                        let Some(r) = s.running.as_mut().filter(|r| r.job.info.id == id) else {
                            return false;
                        };
                        if r.update() {
                            s.finished = false;
                            s.scroll = ScrollHandle::new();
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
        let message = format!("{} · {}", r.job.info.kind.title(), detail);
        // A session history entry only needs a few paths for locating the
        // result. Never retain the closure, password or full source list.
        let locate = outputs.iter().take(32).cloned().collect();
        outputs.truncate(2048);
        self.remember(Receipt {
            info: r.job.info,
            outcome,
            detail,
            outputs: locate,
            took: r.start.elapsed(),
        });
        cx.emit(Event::Completed {
            outputs,
            message,
            warn,
        });
        self.launch(cx);
        if !self.busy() {
            self.finished = true;
            self.closing = false;
            self.scroll = ScrollHandle::new();
        }
        cx.notify();
    }
    fn remember(&mut self, receipt: Receipt) {
        self.history.push_front(receipt);
        self.history.truncate(HISTORY);
    }
    fn remove(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(i) = self.waiting.iter().position(|v| v.info.id == id)
            && let Some(job) = self.waiting.remove(i)
        {
            self.remember(Receipt {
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
    pub(super) fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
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
    use super::{fraction, json, processed};
    #[test]
    fn progress_resists_overruns_and_has_no_fake_totals() {
        assert_eq!(fraction(&json!({"total":0})), None);
        assert_eq!(fraction(&json!({"copied":10,"total":8})), Some(1.));
        assert_eq!(
            fraction(&json!({"groups":2,"groupDone":30,"groupTotal":60,"published":1})),
            Some(0.75)
        );
        assert_eq!(processed(&json!({"copied":3,"transferred":7})), 10);
    }
}
