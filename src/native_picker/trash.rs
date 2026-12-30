//! The native Recycle Bin uses opaque, window-local deletion tickets. Original
//! paths are for display and copy only. Scoped profiles never construct a Bin.
use super::{
    appearance::{BODY, LINE, META},
    progress::{Display, Meter},
    view::{Palette, action, bytes, glyph, icon_button},
    *,
};
use crate::files::bin::{Bin, Phase, Progress, Tally};
use gpui_component::tooltip::Tooltip;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    #[serde(default)]
    id: String,
    name: String,
    original: String,
    #[serde(default)]
    is_dir: bool,
    deleted: Option<i64>,
    size: Option<u64>,
}
#[derive(Clone)]
enum Backend {
    Windows(Arc<Bin>),
    Demo {
        fixture: PathBuf,
        removed: BTreeSet<String>,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    List,
    Restore,
    Delete,
    Empty,
}

impl Op {
    fn title(self) -> &'static str {
        match self {
            Self::List => t("正在读取…", "Loading…"),
            Self::Restore => t("正在还原…", "Restoring…"),
            Self::Delete => t("正在永久删除…", "Deleting permanently…"),
            Self::Empty => t("正在清空回收站…", "Emptying the Recycle Bin…"),
        }
    }
}

// Snapshot the original order alongside the opaque tickets. This lets the
// pane resolve a progress index without passing file names through the Shell
// progress channel or looking up original paths that may no longer exist.
struct Request {
    kind: Op,
    ids: Vec<String>,
    indices: Vec<usize>,
    total: Tally,
}

impl Request {
    fn new(kind: Op) -> Self {
        Self {
            kind,
            ids: vec![],
            indices: vec![],
            total: Tally::default(),
        }
    }
    fn selection(kind: Op, items: &[Item], selected: &BTreeSet<usize>) -> Self {
        let mut request = Self::new(kind);
        for (index, item) in items.iter().enumerate() {
            if kind == Op::Empty || selected.contains(&index) {
                request.indices.push(index);
                request.ids.push(item.id.clone());
                request.total.add(item.size);
            }
        }
        request
    }
}
pub(super) struct State {
    backend: Backend,
    items: Vec<Item>,
    shown: Vec<usize>,
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    cursor: Option<usize>,
    needle: String,
    partial: bool,
    confirm: Option<Request>,
    task: Option<Op>,
    progress: Option<(Display, Meter)>,
    note: String,
    failed: bool,
    serial: Arc<AtomicU64>,
    scroll: UniformListScrollHandle,
}

impl State {
    pub(super) fn new(session: &Session) -> Self {
        let backend = if session.roots.is_empty() {
            Backend::Windows(Arc::new(Bin::default()))
        } else {
            Backend::Demo {
                fixture: session.storage.join("recycle-fixture.json"),
                removed: BTreeSet::new(),
            }
        };
        Self {
            backend,
            items: vec![],
            shown: vec![],
            selected: BTreeSet::new(),
            anchor: None,
            cursor: None,
            needle: String::new(),
            partial: false,
            confirm: None,
            task: None,
            progress: None,
            note: String::new(),
            failed: false,
            serial: Arc::new(AtomicU64::new(0)),
            scroll: UniformListScrollHandle::new(),
        }
    }
    pub(super) fn active(&self) -> bool {
        self.task.is_some_and(|k| k != Op::List)
    }
    pub(super) fn modal(&self) -> bool {
        self.confirm.is_some() || self.active()
    }
    fn may_empty(&self) -> bool {
        self.task.is_none()
            && !self.partial
            && !self.items.is_empty()
            && self.needle.is_empty()
            && self.shown.len() == self.items.len()
    }
    fn filter(&mut self, query: &str) {
        self.needle = query.trim().to_lowercase();
        self.shown = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                (self.needle.is_empty()
                    || r.name.to_lowercase().contains(&self.needle)
                    || r.original.to_lowercase().contains(&self.needle))
                .then_some(i)
            })
            .collect();
        self.anchor = None;
        self.cursor = None;
        self.selected.clear();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }
    fn choose(&mut self, pos: usize, shift: bool, ctrl: bool) {
        let Some(&i) = self.shown.get(pos) else {
            return;
        };
        if !ctrl {
            self.selected.clear();
        }
        if shift {
            let start = self.anchor.unwrap_or(pos);
            self.selected
                .extend(self.shown[start.min(pos)..=start.max(pos)].iter().copied());
        } else {
            self.anchor = Some(pos);
            if !self.selected.insert(i) {
                self.selected.remove(&i);
            }
        }
        self.cursor = Some(pos);
        self.scroll.scroll_to_item(pos, ScrollStrategy::Nearest);
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.serial.fetch_add(1, Ordering::Relaxed);
    }
}

fn fixture(path: &Path, removed: &BTreeSet<String>) -> Result<(Vec<Item>, bool), String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], false)),
        Err(e) => return Err(e.to_string()),
    };
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(t("请求格式无效。", "Invalid request.").into());
    }
    let mut rows: Vec<Item> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    for (i, r) in rows.iter_mut().enumerate() {
        r.id = format!("demo-{i}");
    }
    rows.retain(|r| !removed.contains(&r.id));
    let partial = rows.len() > 5000;
    rows.truncate(5000);
    Ok((rows, partial))
}
fn volume(total: Tally) -> Option<String> {
    if total.unknown == 0 {
        Some(bytes(total.bytes))
    } else if total.bytes > 0 {
        Some(format!("≥ {}", bytes(total.bytes)))
    } else {
        None
    }
}
fn summary(kind: Op, total: Tally) -> String {
    let n = total.count;
    let mut text = if kind == Op::Restore {
        crate::i18n::fmt!("已还原 {n} 项","{n} restored";n)
    } else {
        crate::i18n::fmt!("已永久删除 {n} 项","{n} permanently deleted";n)
    };
    if n > 0
        && let Some(size) = volume(total)
    {
        text += &format!(" · {size}");
    }
    text
}
enum Reply {
    List(Vec<Item>, bool),
    Progress(Progress),
    DemoDone(Vec<String>),
    Done(Result<Value, String>),
    Failed(String),
}

// An isolated profile can pace synthetic progress through the real UI.
// Only the in-memory demo reaches this function. Unconfigured fixtures
// return immediately and Shell operations never use these timings.
fn demo_steps(ticket: u64, sizes: &[Option<u64>], tx: &async_channel::Sender<Reply>) {
    let mut processed = Tally::default();
    for chunk in sizes.chunks(sizes.len().div_ceil(100).max(1)) {
        let sample = Progress {
            job: ticket,
            phase: Phase::Processing,
            position: processed.count,
            total: sizes.len(),
            processed,
        };
        if tx.force_send(Reply::Progress(sample)).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(44));
        for &size in chunk {
            processed.add(size)
        }
    }
}

impl Browser {
    pub(super) fn bin_list(&mut self, cx: &mut Context<Self>) {
        if self.source != "bin"
            || self.session.mode != Mode::Browse
            || self.bin.task.is_some()
            || self.bin.confirm.is_some()
        {
            return;
        }
        self.bin.note.clear();
        self.bin.failed = false;
        self.bin_request(Request::new(Op::List), 0, cx);
    }
    pub(super) fn bin_filter(&mut self, cx: &mut Context<Self>) {
        if self.bin.modal() {
            return;
        }
        self.bin.filter(&self.filter.read(cx).value());
        cx.notify();
    }
    fn bin_request(&mut self, request: Request, hwnd: isize, cx: &mut Context<Self>) {
        if self.source != "bin" || self.session.mode != Mode::Browse || self.bin.active() {
            return;
        }
        let Request {
            kind,
            ids,
            indices,
            total,
        } = request;
        if kind != Op::List && ids.is_empty() {
            return;
        }
        let serial = self.bin.serial.clone();
        let ticket = serial.fetch_add(1, Ordering::Relaxed) + 1;
        self.bin.task = Some(kind);
        self.bin.progress = (kind != Op::List).then(|| {
            let display = Display {
                title: kind.title().to_owned(),
                total: total.count as u64,
                total_bytes: (total.unknown == 0 || total.bytes > 0).then_some(total.bytes),
                partial: total.unknown != 0,
                ..Display::default()
            };
            (display, Meter::default())
        });
        if kind == Op::List {
            self.bin.items.clear();
            self.bin.partial = false;
            self.bin_filter(cx);
        }
        cx.notify();
        let backend = self.bin.backend.clone();
        let demo_sizes = if kind != Op::List
            && matches!(backend, Backend::Demo { .. })
            && std::env::var("FILESKIFF_RECYCLE_QA").as_deref() == Ok("1")
        {
            indices.iter().map(|&i| self.bin.items[i].size).collect()
        } else {
            Vec::new()
        };
        let (tx, rx) = async_channel::bounded(2);
        let run = move |tx: &async_channel::Sender<Reply>| -> Result<Reply, String> {
            let (mut rows, partial) = match backend {
                Backend::Demo { .. } if kind != Op::List => {
                    demo_steps(ticket, &demo_sizes, tx);
                    return Ok(Reply::DemoDone(ids));
                }
                Backend::Demo {
                    fixture: path,
                    removed,
                } => fixture(&path, &removed)?,
                Backend::Windows(bin) => {
                    let action = match kind {
                        Op::List => "list",
                        Op::Restore => "restore",
                        Op::Empty | Op::Delete => "delete",
                    };
                    let args = json!({
                        "action":action,"ids":ids,"acknowledged":action=="delete","job":ticket
                    });
                    let result = bin.request(
                        &args,
                        hwnd,
                        &|| serial.load(Ordering::Relaxed) != ticket,
                        |progress| {
                            let _ = tx.force_send(Reply::Progress(progress));
                        },
                    );
                    if kind != Op::List {
                        return Ok(Reply::Done(result));
                    }
                    let mut v = result?;
                    let rows = serde_json::from_value::<Vec<Item>>(v["items"].take())
                        .map_err(|e| e.to_string())?;
                    (
                        rows,
                        v["truncated"] == true || v["skipped"].as_u64().unwrap_or(0) > 0,
                    )
                }
            };
            rows.sort_by_key(|item| std::cmp::Reverse(item.deleted));
            Ok(Reply::List(rows, partial))
        };
        let launch = std::thread::Builder::new()
            .name("fileskiff-native-bin".into())
            .spawn(move || {
                let result = run(&tx).unwrap_or_else(Reply::Failed);
                let _ = tx.force_send(result);
            });
        if let Err(e) = launch {
            self.bin.task = None;
            self.bin.progress = None;
            self.bin.failed = true;
            self.bin.note = e.to_string();
            cx.notify();
            return;
        }
        if kind != Op::List {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    if !this
                        .update(cx, |s, cx| {
                            if s.bin.serial.load(Ordering::Relaxed) != ticket || !s.bin.active() {
                                return false;
                            }
                            if let Some((display, meter)) = &mut s.bin.progress {
                                meter.record(display.done, display.bytes, false);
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
        cx.spawn(async move |this, cx| {
            loop {
                let reply = rx.recv().await.unwrap_or_else(|_| {
                    // A worker exiting without its terminal reply must not
                    // leave a permanent modal or a repeating animation timer.
                    let error =
                        t("文件任务意外中断。", "File task interrupted unexpectedly.").to_owned();
                    if kind == Op::List {
                        Reply::Failed(error)
                    } else {
                        Reply::Done(Err(error))
                    }
                });
                let finished = !matches!(reply, Reply::Progress(_));
                if this
                    .update(cx, |b, cx| {
                        if b.bin.serial.load(Ordering::Relaxed) != ticket {
                            return;
                        }
                        if finished {
                            b.bin.task = None;
                            b.bin.progress = None;
                        }
                        match reply {
                            Reply::Progress(v) => {
                                let Some((display, meter)) = &mut b.bin.progress else {
                                    return;
                                };
                                if v.job != ticket || v.total != total.count {
                                    return;
                                }
                                display.title = match v.phase {
                                    Phase::Checking => t("正在核对…", "Checking…"),
                                    Phase::Verifying => {
                                        t("正在核实操作结果…", "Verifying the result…")
                                    }
                                    Phase::Processing => kind.title(),
                                }
                                .to_owned();
                                display.item.clear();
                                if v.phase == Phase::Processing
                                    && let Some(item) =
                                        indices.get(v.position).and_then(|&i| b.bin.items.get(i))
                                {
                                    display.item.clone_from(&item.name);
                                }
                                display.checking =
                                    (v.phase == Phase::Checking).then_some(v.position as u64);
                                display.done = v.processed.count as u64;
                                display.bytes = v.processed.bytes;
                                display.partial_done = v.processed.unknown > 0;
                                let handled = match v.phase {
                                    Phase::Checking => 0,
                                    Phase::Processing => v.position,
                                    Phase::Verifying => v.total,
                                };
                                display.failed = handled.saturating_sub(v.processed.count) as u64;
                                display.fraction = (v.phase != Phase::Checking)
                                    .then(|| handled as f32 / v.total.max(1) as f32);
                                display.finishing = v.phase == Phase::Verifying;
                                meter.record(display.done, display.bytes, false);
                            }
                            Reply::List(items, partial) => {
                                b.bin.items = items;
                                b.bin.partial = partial;
                                b.bin_filter(cx);
                            }
                            Reply::Failed(error) => {
                                b.bin.note = error;
                                b.bin.failed = true;
                            }
                            Reply::DemoDone(ids) => {
                                if let Backend::Demo { removed, .. } = &mut b.bin.backend {
                                    removed.extend(ids);
                                    b.bin.items.retain(|r| !removed.contains(&r.id));
                                    b.bin.note = summary(kind, total);
                                    b.bin.failed = false;
                                    b.bin_filter(cx);
                                }
                            }
                            Reply::Done(result) => {
                                let (note, failure) = match result {
                                    Err(error) => (error, true),
                                    Ok(v) => {
                                        let succeeded =
                                            v["succeeded"].as_u64().unwrap_or(0) as usize;
                                        let verified = Tally {
                                            count: succeeded,
                                            bytes: v["succeededBytes"].as_u64().unwrap_or(0),
                                            unknown: v["unknownSize"].as_u64().unwrap_or(0)
                                                as usize,
                                        };
                                        let mut text = summary(kind, verified);
                                        let failed = v["failed"].as_array().map_or(0, Vec::len);
                                        if failed > 0 {
                                            let n = failed;
                                            let r = &v["failed"][0];
                                            text += &format!(
                                                " · {} · {} · {}",
                                                crate::i18n::fmt!("未完成 {n} 项","{n} failed";n),
                                                r["name"].as_str().unwrap_or_default(),
                                                r["message"].as_str().unwrap_or_default()
                                            );
                                        }
                                        (text, failed > 0)
                                    }
                                };
                                b.bin.note = note;
                                b.bin.failed = failure;
                                cx.emit(PaneEvent::Refresh);
                                b.bin_request(Request::new(Op::List), 0, cx);
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                    || finished
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn bin_ask(&mut self, kind: Op, w: &mut Window, cx: &mut Context<Self>) {
        if self.source != "bin" || self.bin.task.is_some() || self.bin.modal() {
            return;
        }
        let b = &self.bin;
        if kind == Op::Empty && !b.may_empty() {
            return;
        }
        let request = Request::selection(kind, &b.items, &b.selected);
        if request.ids.is_empty() {
            return;
        }
        self.focus.focus(w, cx);
        if kind == Op::Restore {
            self.bin_request(request, placement::hwnd(w).unwrap_or(0), cx);
        } else {
            self.bin.confirm = Some(request);
            cx.notify();
        }
    }
    fn bin_confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(request) = self.bin.confirm.take() {
            self.bin_request(request, placement::hwnd(w).unwrap_or(0), cx);
        }
    }
    fn bin_copy(&mut self, cx: &mut Context<Self>) {
        let paths = self
            .bin
            .selected
            .iter()
            .filter_map(|i| self.bin.items.get(*i).map(|r| r.original.clone()))
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\r\n")));
            self.bin.note = t("已复制路径", "Path copied").into();
            self.bin.failed = false;
            cx.notify();
        }
    }
    pub(super) fn bin_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if self.bin.modal() {
            if !e.is_held {
                if key == "escape" {
                    self.bin.confirm = None;
                    cx.notify();
                } else if key == "enter" {
                    self.bin_confirm(w, cx);
                }
            }
        } else if !self.focus.is_focused(w) {
            return false;
        } else {
            match key {
                "a" if m.control => {
                    self.bin.selected = self.bin.shown.iter().copied().collect();
                    cx.notify();
                }
                "c" if m.control => self.bin_copy(cx),
                "delete" if !e.is_held => self.bin_ask(Op::Delete, w, cx),
                "escape" if !self.bin.selected.is_empty() => {
                    self.bin.selected.clear();
                    cx.notify();
                }
                "escape" | "backspace" => self.history(true, w, cx),
                "up" | "down" if !m.alt && !self.bin.shown.is_empty() => {
                    let pos = if key == "down" {
                        self.bin
                            .cursor
                            .map_or(0, |i| i + 1)
                            .min(self.bin.shown.len() - 1)
                    } else {
                        self.bin.cursor.unwrap_or(0).saturating_sub(1)
                    };
                    self.bin.choose(pos, m.shift, false);
                    cx.notify();
                }
                "f5" => self.bin_list(cx),
                "delete" | "f2" | "space" | "enter" | "f7" => (),
                "x" | "v" | "n" | "h" | "d" if m.control => (),
                _ => return false,
            }
        }
        cx.stop_propagation();
        true
    }
}

impl Browser {
    pub(super) fn bin_commands(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let selected = !self.bin.selected.is_empty() && self.bin.task.is_none();
        let mut bar = div()
            .h(px(36.))
            .items_center()
            .px_3()
            .gap_1()
            .flex()
            .flex_none()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider);
        for (id, kind, name) in [
            ("restore", Op::Restore, t("还原所选", "Restore selected")),
            ("delete", Op::Delete, t("永久删除", "Delete permanently")),
            ("empty", Op::Empty, t("清空回收站", "Empty Recycle Bin")),
        ] {
            let enabled = if kind == Op::Empty {
                self.bin.may_empty()
            } else {
                selected
            };
            bar = bar.child(
                action(id, name, p, false)
                    .when(kind == Op::Delete, |d| {
                        d.tooltip(crate::native_picker::view::hint_in(
                            crate::native_picker::keys::Scope::Bin,
                            t("永久删除", "Delete permanently"),
                            "Delete",
                        ))
                    })
                    .h(px(30.))
                    .px_2()
                    .text_size(px(META))
                    .line_height(px(18.))
                    .border_color(transparent_black())
                    .bg(p.chrome)
                    .when(!enabled, |d| d.opacity(0.45).cursor_default())
                    .when(enabled, |d| {
                        d.text_color(if kind == Op::Restore {
                            p.active
                        } else {
                            p.danger
                        })
                        .on_click(cx.listener(move |s, _, w, cx| s.bin_ask(kind, w, cx)))
                    }),
            );
        }
        bar.child(
            icon_button("copy-original", "\u{e8c8}", p)
                .tooltip(crate::native_picker::view::hint_in(
                    crate::native_picker::keys::Scope::Bin,
                    t("复制原路径", "Copy original path"),
                    "Ctrl+C",
                ))
                .when(!selected, |d| d.opacity(0.45).cursor_default())
                .when(selected, |d| {
                    d.on_click(cx.listener(|s, _, _, cx| s.bin_copy(cx)))
                }),
        )
        .child(div().flex_1())
        .child(
            icon_button("bin-refresh", "\u{e72c}", p)
                .tooltip(crate::native_picker::view::hint(t("刷新", "Refresh"), "F5"))
                .on_click(cx.listener(|s, _, _, cx| s.bin_list(cx))),
        )
    }

    pub(super) fn bin_view(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bin;
        let wide = self.pane_width > 518.;
        let demo = matches!(b.backend, Backend::Demo { .. });
        let title = if demo {
            t("回收站演示", "Recycle Bin demo")
        } else {
            t("回收站", "Recycle Bin")
        };
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_3()
                    .flex_none()
                    .h(px(36.))
                    .gap_2()
                    .bg(p.bg)
                    .text_size(px(BODY))
                    .line_height(px(LINE))
                    .child(glyph("\u{e74d}").text_color(p.bin))
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().flex_1())
                    .child(
                        icon_button("bin-back", "\u{e711}", p)
                            .tooltip(crate::native_picker::view::hint_in(
                                crate::native_picker::keys::Scope::Bin,
                                t("后退", "Back"),
                                "Backspace",
                            ))
                            .on_click(cx.listener(|s, _, w, cx| s.history(true, w, cx))),
                    ),
            );
        if b.partial {
            body = body.child(div().p_2().text_size(px(12.)).text_color(p.danger).child(t(
                "列表不完整，无法清空回收站。",
                "The list is incomplete. Emptying the Recycle Bin is disabled.",
            )));
        }
        if !b.note.is_empty() {
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(META))
                    .line_height(px(18.))
                    .text_color(if b.failed { p.danger } else { p.active })
                    .line_clamp(4)
                    .child(b.note.clone()),
            );
        }
        if b.shown.is_empty() {
            let empty = if b.task.is_some() {
                t("正在读取…", "Loading…")
            } else if b.failed || b.partial {
                t(
                    "未能读取回收站中的项目",
                    "Could not read items from the Recycle Bin",
                )
            } else if b.needle.is_empty() {
                t("回收站是空的", "The Recycle Bin is empty")
            } else {
                t("没有匹配项", "No matches")
            };
            return body
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_1()
                        .flex_col()
                        .gap_3()
                        .text_size(px(BODY))
                        .line_height(px(LINE))
                        .text_color(p.dim)
                        .when(b.task.is_none(), |d| {
                            let icon = if b.failed || b.partial {
                                "\u{e7ba}"
                            } else if b.needle.is_empty() {
                                "\u{e74d}"
                            } else {
                                "\u{e721}"
                            };
                            d.child(glyph(icon).text_size(px(28.)).text_color(p.subtle))
                        })
                        .child(empty),
                )
                .into_any_element();
        }
        let labels = div()
            .h(px(30.))
            .px_3()
            .flex_none()
            .flex()
            .items_center()
            .text_size(px(META))
            .line_height(px(18.))
            .text_color(p.dim)
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .child(div().flex_1().child(format!(
                "{}  ·  {}",
                t("名称", "Name"),
                t("原位置", "Original location")
            )))
            .when(wide, |d| {
                d.child(div().w(px(143.)).child(t("删除时间", "Date deleted")))
            })
            .child(div().w(px(84.)).text_right().child(t("大小", "Size")));
        let list = uniform_list(
            "deleted-items",
            b.shown.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|pos| {
                        let i = *s.bin.shown.get(pos)?;
                        let r = s.bin.items.get(i)?;
                        let chosen = s.bin.selected.contains(&i);
                        let hint = r.original.clone();
                        let size = r.size.filter(|_| !r.is_dir).map(bytes).unwrap_or_default();
                        Some(
                            div()
                                .id(("deleted", pos))
                                .flex()
                                .w_full()
                                .items_center()
                                .px_3()
                                .h(px(51.))
                                .gap_2()
                                .text_size(px(BODY))
                                .line_height(px(LINE))
                                .when(chosen, |d| d.bg(p.selected))
                                .hover(move |d| d.bg(if chosen { p.selected } else { p.over }))
                                .child(
                                    glyph(if r.is_dir { "\u{e8b7}" } else { "\u{e7c3}" })
                                        .text_color(p.dim),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().child(r.name.clone()))
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(META))
                                                .line_height(px(18.))
                                                .text_color(p.dim)
                                                .child(r.original.clone()),
                                        ),
                                )
                                .when(wide, |d| {
                                    d.child(
                                        div()
                                            .w(px(135.))
                                            .text_size(px(12.))
                                            .text_color(p.dim)
                                            .child(data::modified(r.deleted)),
                                    )
                                })
                                .child(
                                    div()
                                        .w(px(84.))
                                        .text_right()
                                        .text_color(p.dim)
                                        .text_size(px(12.))
                                        .child(size),
                                )
                                .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                    if s.bin.task.is_none() {
                                        let m = e.modifiers();
                                        s.bin.choose(pos, m.shift, m.control);
                                        s.focus.focus(w, cx);
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&b.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        let footer = div()
            .flex_none()
            .px_3()
            .py_2()
            .text_size(px(META))
            .line_height(px(18.))
            .text_color(p.dim)
            .border_t_1()
            .border_color(p.divider)
            .child(format!(
                "{} / {} {}",
                b.selected.len(),
                b.shown.len(),
                t("项", "items")
            ));
        body.child(labels)
            .child(list)
            .child(footer)
            .into_any_element()
    }

    pub(super) fn bin_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.source != "bin" || !self.bin.modal() {
            return None;
        }
        // Brief work should not flash another dialog after confirmation.
        // Still shield the list from clicks while its tickets are consumed.
        if let Some((_, meter)) = &self.bin.progress
            && meter.elapsed() < super::progress::SHOW_AFTER
        {
            return Some(div().absolute().inset_0().occlude().into_any_element());
        }
        let p = Palette::new(self.session.dark);
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px(if self.bin.confirm.is_some() {
                412.
            } else {
                468.
            }))
            .max_w_full()
            .rounded_lg()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(BODY))
            .line_height(px(LINE))
            .p_5()
            .gap_4()
            .shadow_lg();
        if let Some(req) = &self.bin.confirm {
            let n = req.ids.len();
            let title = if req.kind == Op::Empty {
                crate::i18n::fmt!("永久删除回收站中的全部 {n} 项？","Permanently delete all {n} items in the Recycle Bin?";n)
            } else {
                crate::i18n::fmt!("永久删除所选的 {n} 项？","Permanently delete {n} selected items?";n)
            };
            let explanation = if matches!(self.bin.backend, Backend::Demo { .. }) {
                t("回收站演示", "Recycle Bin demo")
            } else {
                t("此操作无法撤销。", "This cannot be undone.")
            };
            let explanation = match volume(req.total) {
                Some(amount) => format!("{} {amount} · {explanation}", t("总计", "Total")),
                None => format!("{} · {explanation}", t("大小未知", "Size unknown")),
            };
            panel = panel
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(16.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(glyph("\u{e7ba}").text_color(p.danger))
                        .child(div().flex_1().min_w_0().child(title)),
                )
                .child(div().text_color(p.dim).child(explanation))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            action("cancel-delete", t("取消", "Cancel"), p, false).on_click(
                                cx.listener(|s, _, _, cx| {
                                    s.bin.confirm = None;
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            action(
                                "confirm-delete",
                                t("永久删除", "Delete permanently"),
                                // The common button also derives its hover and
                                // border from active. Keep the danger role there.
                                Palette {
                                    active: p.danger,
                                    on_active: p.bg,
                                    ..p
                                },
                                true,
                            )
                            .on_click(cx.listener(|s, _, w, cx| s.bin_confirm(w, cx))),
                        ),
                );
        } else if let Some((display, meter)) = &self.bin.progress {
            panel = panel.child(display.render(meter, p));
        }
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000070))
                .occlude()
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{BTreeSet, Item, Op, Request, Tally, fixture, json, summary, volume};

    #[test]
    fn planned_sizes_follow_ticket_order_and_ignore_unselected_rows() {
        let rows = [Some(1200), None, Some(40), Some(2)]
            .into_iter()
            .enumerate()
            .map(|(i, size)| Item {
                id: format!("opaque-{i}"),
                name: "same.txt".into(),
                original: r"D:\same.txt".into(),
                is_dir: size.is_none(),
                deleted: None,
                size,
            })
            .collect::<Vec<_>>();
        let selected = BTreeSet::from([3, 1, 2]);
        for kind in [Op::Delete, Op::Restore] {
            let request = Request::selection(kind, &rows, &selected);
            assert_eq!(request.indices, vec![1, 2, 3]);
            assert_eq!(request.ids, vec!["opaque-1", "opaque-2", "opaque-3"]);
            assert_eq!(
                request.total,
                Tally {
                    count: 3,
                    bytes: 42,
                    unknown: 1
                }
            );
            assert_eq!(volume(request.total).as_deref(), Some("≥ 42 B"));
        }
        let empty = Request::selection(Op::Empty, &rows, &BTreeSet::new());
        assert_eq!(
            empty.total,
            Tally {
                count: 4,
                bytes: 1242,
                unknown: 1
            }
        );
        assert!(
            Request::selection(Op::Delete, &rows, &BTreeSet::new())
                .ids
                .is_empty()
        );
    }

    #[test]
    fn verified_bytes_do_not_guess_unknown_or_failed_work() {
        let mut verified = Tally::default();
        assert!(!summary(Op::Delete, verified).contains("0 B"));
        verified.add(Some(0));
        assert!(summary(Op::Restore, verified).contains("0 B"));
        verified.add(None);
        assert_eq!(volume(verified), None);
        verified.add(Some(88));
        assert!(summary(Op::Empty, verified).contains("≥ 88 B"));
    }

    #[test]
    fn demo_ids_are_internal_and_names_are_display_only() {
        let temp = tempfile::tempdir().unwrap();
        let f = temp.path().join("recycle-fixture.json");
        let entry = json!({"id":"not trusted","original":"D:\\fake\\test.txt","name":"test.txt"});
        std::fs::write(&f, serde_json::to_vec(&json!([entry, entry])).unwrap()).unwrap();
        let (rows, partial) = fixture(&f, &BTreeSet::new()).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(!partial);
        assert_eq!(rows[0].id, "demo-0");
        assert_ne!(rows[0].id, rows[1].id);
        let (rows, _) = fixture(&f, &BTreeSet::from(["demo-0".into()])).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "demo-1");
        assert_eq!(
            fixture(&temp.path().join("none"), &BTreeSet::new())
                .unwrap()
                .0
                .len(),
            0
        );
    }
}
