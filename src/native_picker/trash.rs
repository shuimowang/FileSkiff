//! The native Recycle Bin uses opaque, window-local deletion tickets. Original
//! paths are for display and copy only. Scoped profiles never construct a Bin.
use super::{
    appearance::{BODY, LINE, META},
    view::{Palette, action, bytes, glyph, icon_button},
    *,
};
use crate::files::bin::Bin;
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

struct Confirm {
    kind: Op,
    ids: Vec<String>,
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
    confirm: Option<Confirm>,
    task: Option<Op>,
    progress: String,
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
            progress: String::new(),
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
fn summary(kind: Op, n: usize) -> String {
    if kind == Op::Restore {
        crate::i18n::fmt!("已还原 {n} 项","{n} restored";n)
    } else {
        crate::i18n::fmt!("已永久删除 {n} 项","{n} permanently deleted";n)
    }
}
enum Reply {
    List(Vec<Item>, bool),
    Progress(Value),
    Done(Result<Value, String>),
    Failed(String),
}

impl Browser {
    pub(super) fn bin_list(&mut self, cx: &mut Context<Self>) {
        if self.source != "bin" || self.session.mode != Mode::Browse || self.bin.modal() {
            return;
        }
        self.bin.note.clear();
        self.bin.failed = false;
        self.bin_request(Op::List, vec![], 0, cx);
    }
    pub(super) fn bin_filter(&mut self, cx: &mut Context<Self>) {
        if self.bin.modal() {
            return;
        }
        self.bin.filter(&self.filter.read(cx).value());
        cx.notify();
    }
    fn bin_request(&mut self, kind: Op, ids: Vec<String>, hwnd: isize, cx: &mut Context<Self>) {
        if self.source != "bin" || self.session.mode != Mode::Browse || self.bin.active() {
            return;
        }
        if kind != Op::List && ids.is_empty() {
            return;
        }
        if let Backend::Demo { removed, .. } = &mut self.bin.backend
            && kind != Op::List
        {
            let n = ids.len();
            removed.extend(ids);
            self.bin.items.retain(|r| !removed.contains(&r.id));
            self.bin.note = summary(kind, n);
            self.bin.failed = false;
            self.bin_filter(cx);
            return;
        }
        let serial = self.bin.serial.clone();
        let ticket = serial.fetch_add(1, Ordering::Relaxed) + 1;
        self.bin.task = Some(kind);
        self.bin.progress = match kind {
            Op::List => t("正在读取…", "Loading…"),
            Op::Restore => t("正在还原…", "Restoring…"),
            Op::Delete => t("正在永久删除…", "Deleting permanently…"),
            Op::Empty => t("正在清空回收站…", "Emptying the Recycle Bin…"),
        }
        .into();
        if kind == Op::List {
            self.bin.items.clear();
            self.bin.partial = false;
            self.bin_filter(cx);
        }
        cx.notify();
        let backend = match &self.bin.backend {
            Backend::Windows(bin) => Backend::Windows(bin.clone()),
            Backend::Demo { fixture, removed } => Backend::Demo {
                fixture: fixture.clone(),
                removed: removed.clone(),
            },
        };
        let (tx, rx) = async_channel::bounded(2);
        let launch=std::thread::Builder::new().name("fileskiff-native-bin".into()).spawn(move||{
            let run=|| ->Result<Reply,String>{
                let (mut rows,partial)=match backend{
                    Backend::Demo{fixture:path,removed}=>fixture(&path,&removed)?,
                    Backend::Windows(bin)=>{
                        let action=match kind{Op::List=>"list",Op::Restore=>"restore",Op::Empty|Op::Delete=>"delete"};
                        let args=json!({"action":action,"ids":ids,"acknowledged":action=="delete","job":ticket});
                        let result=bin.request(&args,hwnd,&||serial.load(Ordering::Relaxed)!=ticket,|progress|{
                            let _=tx.force_send(Reply::Progress(json!(progress)));
                        });
                        if kind!=Op::List{return Ok(Reply::Done(result));}
                        let mut v=result?;
                        let rows=serde_json::from_value::<Vec<Item>>(v["items"].take()).map_err(|e|e.to_string())?;
                        (rows,v["truncated"]==true||v["skipped"].as_u64().unwrap_or(0)>0)
                    }
                };
                rows.sort_by_key(|item|std::cmp::Reverse(item.deleted));
                Ok(Reply::List(rows,partial))
            };
            let result=run().unwrap_or_else(Reply::Failed);
            let _=tx.force_send(result);
        });
        if let Err(e) = launch {
            self.bin.task = None;
            self.bin.failed = true;
            self.bin.note = e.to_string();
            cx.notify();
            return;
        }
        cx.spawn(async move |this, cx| {
            while let Ok(reply) = rx.recv().await {
                if this
                    .update(cx, |b, cx| {
                        if b.bin.serial.load(Ordering::Relaxed) != ticket {
                            return;
                        }
                        match reply {
                            Reply::Progress(v) => {
                                let text = match v[1].as_str() {
                                    Some("checking") => t("正在核对…", "Checking…"),
                                    Some("verifying") => {
                                        t("正在核实操作结果…", "Verifying the result…")
                                    }
                                    _ if kind == Op::Restore => t("正在还原…", "Restoring…"),
                                    _ => t("正在永久删除…", "Deleting permanently…"),
                                };
                                b.bin.progress = format!("{}  {} / {}", text, v[2], v[3]);
                            }
                            Reply::List(items, partial) => {
                                b.bin.task = None;
                                b.bin.items = items;
                                b.bin.partial = partial;
                                b.bin_filter(cx);
                            }
                            Reply::Failed(error) => {
                                b.bin.task = None;
                                b.bin.note = error;
                                b.bin.failed = true;
                            }
                            Reply::Done(result) => {
                                b.bin.task = None;
                                let (note, failure) = match result {
                                    Err(error) => (error, true),
                                    Ok(v) => {
                                        let succeeded =
                                            v["succeeded"].as_u64().unwrap_or(0) as usize;
                                        let mut text = summary(kind, succeeded);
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
                                b.bin_request(Op::List, vec![], 0, cx);
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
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
        let ids = if kind == Op::Empty {
            b.items.iter().map(|r| r.id.clone()).collect::<Vec<_>>()
        } else {
            b.selected
                .iter()
                .filter_map(|i| b.items.get(*i).map(|r| r.id.clone()))
                .collect()
        };
        if ids.is_empty() {
            return;
        }
        self.focus.focus(w, cx);
        if kind == Op::Restore {
            self.bin_request(kind, ids, placement::hwnd(w).unwrap_or(0), cx);
        } else {
            self.bin.confirm = Some(Confirm { kind, ids });
            cx.notify();
        }
    }
    fn bin_confirm(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(Confirm { kind, ids }) = self.bin.confirm.take() {
            self.bin_request(kind, ids, placement::hwnd(w).unwrap_or(0), cx);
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
        let p = Palette::new(self.session.dark);
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px(412.))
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
        } else {
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(glyph("\u{e895}").text_color(p.active))
                    .child(self.bin.progress.clone()),
            );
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
    use super::{BTreeSet, fixture, json};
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
