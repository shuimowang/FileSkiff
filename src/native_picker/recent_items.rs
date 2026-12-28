//! The Recent page holds references, never shell objects. Read, mutate and
//! record on the same FIFO so opening Recent or clearing it can't race an
//! earlier visit from this process. The idle consumer parks, with no timer.
use super::{
    view::{Palette, action, hint, icon_button},
    *,
};
use async_channel::{Receiver, Sender, bounded};
use gpui_component::{Disableable, Sizable, switch::Switch};
use std::collections::HashMap;

type Reply = Result<Value, String>;
struct Request {
    storage: PathBuf,
    args: Value,
    reply: Sender<Reply>,
}
struct Queue(Sender<Request>);
impl Global for Queue {}

fn send(storage: &Path, args: Value, cx: &mut App) -> Receiver<Reply> {
    if cx.try_global::<Queue>().is_none() {
        let (sender, receiver) = bounded::<Request>(128);
        cx.set_global(Queue(sender));
        cx.background_executor()
            .spawn(async move {
                while let Ok(job) = receiver.recv().await {
                    let response = crate::recent::request(&job.storage, &job.args);
                    let _ = job.reply.try_send(response);
                }
            })
            .detach();
    }
    let (reply, rx) = bounded(1);
    // If the queue is unavailable a dropped sender signals failure to the UI.
    let _ = cx.global::<Queue>().0.try_send(Request {
        storage: storage.to_owned(),
        args,
        reply,
    });
    rx
}
async fn response(rx: Receiver<Reply>) -> Reply {
    rx.recv()
        .await
        .unwrap_or_else(|_| Err(t("请稍后重试。", "Please try again shortly.").to_owned()))
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Scope {
    #[default]
    All,
    Files,
    Folders,
}
pub(super) struct State {
    enabled: Option<bool>,
    times: HashMap<String, i64>,
    scope: Scope,
    pub(super) order: (Sort, bool),
    pub(super) confirming: bool,
    pending: bool,
    pub(super) record_new_tab: bool,
}
impl Default for State {
    fn default() -> Self {
        Self {
            enabled: None,
            times: HashMap::new(),
            scope: Scope::All,
            order: (Sort::Time, true),
            confirming: false,
            pending: false,
            record_new_tab: false,
        }
    }
}
impl State {
    pub(super) fn leave(&mut self) {
        self.times = HashMap::new();
        self.confirming = false;
        self.enabled = None;
    }
    pub(super) fn ready(&self) -> bool {
        self.enabled.is_some() && !self.pending
    }
    pub(super) fn timestamp(&self, row: &Row) -> data::ModifiedTime {
        data::ModifiedTime::from_ms(self.times.get(&row.path).copied())
    }
    pub(super) fn arrange(&self, rows: &[Row], shown: &mut Vec<usize>, text: &str) {
        // There are at most 100 records. Full paths disambiguate equal names.
        let needle = text.trim().to_lowercase();
        shown.clear();
        shown.extend(rows.iter().enumerate().filter_map(|(idx, row)| {
            let accepted = match self.scope {
                Scope::All => true,
                Scope::Files => !row.dir,
                Scope::Folders => row.dir,
            };
            (accepted && (needle.is_empty() || row.path.to_lowercase().contains(&needle)))
                .then_some(idx)
        }));
        let (sort, desc) = self.order;
        if sort == Sort::Type {
            view::order_by_type(shown, rows, desc);
            return;
        }
        shown.sort_by(|&a, &b| {
            let order = if sort == Sort::Name {
                files::natural(&rows[a].name, &rows[b].name)
            } else {
                self.times
                    .get(&rows[a].path)
                    .cmp(&self.times.get(&rows[b].path))
            };
            if desc { order.reverse() } else { order }
        });
    }
}
impl Browser {
    pub(super) fn record_visit(&self, path: &str, dir: bool, cx: &mut App) {
        if self.session.mode == Mode::Browse
            && !self.session.preview
            && !path.is_empty()
            && data::in_scope(path, &self.session.roots)
        {
            drop(send(
                &self.session.storage,
                json!({"action":"record","path":path,"isDir":dir}),
                cx,
            ));
        }
    }
    pub(super) fn read_recent(&mut self, ticket: u64, w: &mut Window, cx: &mut Context<Self>) {
        self.recent.confirming = false;
        let rx = send(&self.session.storage, json!({"action":"list"}), cx);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = response(rx).await;
            let _ = this.update_in(cx, |s, w, cx| {
                if s.generation != ticket || s.source != "recent" {
                    return;
                }
                s.recent.leave();
                let rows = result.map(|value| {
                    s.recent.enabled = value["enabled"].as_bool();
                    let items = value["items"].as_array().into_iter().flatten();
                    s.recent.times.extend(items.filter_map(|v| {
                        Some((v["path"].as_str()?.to_owned(), v["time"].as_i64()?))
                    }));
                    data::reference_rows(
                        &value,
                        false,
                        &s.session.roots,
                        s.session.picker.as_deref(),
                    )
                });
                s.finish_listing(rows.map(Into::into), w, cx);
            });
        })
        .detach();
    }
    fn change_recent(&mut self, args: Value, w: &mut Window, cx: &mut Context<Self>) {
        if self.source != "recent"
            || self.session.mode != Mode::Browse
            || self.busy
            || !self.recent.ready()
        {
            return;
        }
        self.recent.pending = true;
        self.recent.confirming = false;
        let rx = send(&self.session.storage, args, cx);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = response(rx).await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.recent.pending = false;
                if let Err(e) = result {
                    s.notify_operation(e, true, cx)
                } else if s.source == "recent" {
                    s.refresh_preserving(w, cx)
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn forget_recent(&mut self, all: bool, w: &mut Window, cx: &mut Context<Self>) {
        let items: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(id, _)| all || self.selected.contains(id))
            .filter_map(|(_, row)| {
                let time = self.recent.times.get(&row.path)?;
                Some(json!({"path":row.path,"time":time}))
            })
            .collect();
        if !items.is_empty() {
            self.change_recent(json!({"action":"forget","items":items}), w, cx)
        }
    }
}
impl Browser {
    pub(super) fn recent_bar(&self, p: Palette, cx: &Context<Self>) -> Div {
        let wide = self.pane_width >= 600.;
        let manage = self.session.mode == Mode::Browse;
        let ready = self.recent.ready() && !self.busy;
        let mut line = div()
            .flex()
            .items_center()
            .flex_none()
            .h(px(37.))
            .gap_1()
            .px_2()
            .text_size(px(12.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.edge);
        if self.recent.confirming {
            let question = t(
                "清空全部访问记录？文件和文件夹会保留。",
                "Clear all history? Files and folders will be kept.",
            );
            return line
                .child(
                    div()
                        .id("confirm-info")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.warning)
                        .child(question)
                        .tooltip(hint(question, "")),
                )
                .child(
                    action("recent-cancel", t("取消", "Cancel"), p, false)
                        .h(px(26.))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.recent.confirming = false;
                            cx.notify()
                        })),
                )
                .child(
                    action("recent-confirm", t("清空", "Clear"), p, true)
                        .h(px(26.))
                        .on_click(cx.listener(|s, _, w, cx| s.forget_recent(true, w, cx))),
                );
        }
        let title = t("最近访问", "Recent items");
        if !manage || wide {
            line = line.child(
                div()
                    .flex_none()
                    .px_1()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title),
            );
        }
        line = line.child(
            icon_button("recent-leave", "\u{e711}", p)
                .tooltip(hint(t("后退", "Back"), "Alt+←"))
                .on_click(cx.listener(|s, _, w, cx| s.history(true, w, cx))),
        );
        if manage && self.pane_width >= 350. {
            for (i, (filter, label)) in [
                (Scope::All, t("全部", "All")),
                (Scope::Files, t("文件", "Files")),
                (Scope::Folders, t("文件夹", "Folders")),
            ]
            .into_iter()
            .enumerate()
            {
                let active = self.recent.scope == filter;
                line = line.child(
                    div()
                        .id(("recent-scope", i))
                        .role(Role::Button)
                        .aria_label(label)
                        .aria_selected(active)
                        .px_2()
                        .rounded_md()
                        .flex_none()
                        .flex()
                        .h(px(25.))
                        .items_center()
                        .cursor_pointer()
                        .text_color(if active { p.active } else { p.dim })
                        .when(active, |d| d.bg(p.soft).font_weight(FontWeight::MEDIUM))
                        .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                        .child(label)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.recent.scope != filter {
                                s.recent.scope = filter;
                                s.refilter(w, cx);

                                s.focus.focus(w, cx);
                                cx.notify()
                            }
                        })),
                );
            }
        }
        line = line.child(div().flex_1());
        if manage {
            let enabled = self.recent.enabled == Some(true);
            let label = t("记录最近访问", "Keep recent items");
            let tip = if enabled {
                t(
                    "只记录最近在青屿打开的 100 个项目",
                    "Keeps the last 100 items opened in FileSkiff",
                )
            } else {
                t("已暂停记录新的访问", "New visits are not recorded")
            };
            let clear = t("清空记录", "Clear history");
            let count = self.rows.len();
            let toggle = Switch::new("recent-track")
                .small()
                .text_size(px(12.))
                .disabled(!ready)
                .checked(enabled)
                .color(p.active)
                .accessibility_label(label)
                .tooltip(format!("{label} · {tip}"))
                .on_change(cx.listener(move |s, v: &bool, w, cx| {
                    if ready && *v != enabled {
                        s.change_recent(json!({"action":"enable","enabled":*v}), w, cx);
                    }
                }));
            line = line.child(if self.pane_width >= 445. {
                toggle.label(label)
            } else {
                toggle
            });
            line = line.child(div().h(px(17.)).w(px(1.)).mx_1().bg(p.edge));
            line = line.child(
                div()
                    .id("recent-clear")
                    .h(px(26.))
                    .px_2()
                    .rounded_md()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .items_center()
                    .text_color(p.dim)
                    .when(self.pane_width >= 525., |d| d.child(clear))
                    .when(self.pane_width < 525., |d| d.child(view::glyph("\u{e75c}")))
                    .when(ready && count > 0, |d| {
                        d.cursor_pointer()
                            .hover(move |d| d.bg(p.over).text_color(p.ink))
                    })
                    .tooltip(hint(clear, ""))
                    .role(Role::Button)
                    .aria_label(clear)
                    .when(!ready || count == 0, |d| d.opacity(0.4).cursor_default())
                    .when(ready && count > 0, |d| {
                        d.on_click(cx.listener(|s, _, w, cx| {
                            s.focus.focus(w, cx);
                            s.recent.confirming = true;
                            cx.notify();
                        }))
                    }),
            );
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::{Row, Scope, Sort, State};

    #[test]
    fn show_recent_paths_without_querying_their_files_or_mixing_visit_and_write_times() {
        let mut state = State::default();
        let mut rows = [
            Row::folder(r"D:\设计\Plan 10.txt".into()),
            Row::folder(r"\\fileskiff.invalid\演示\Plan 2.txt".into()),
            Row::folder(r"D:\图片".into()),
        ];
        rows[0].dir = false;
        rows[1].dir = false;
        for (row, time) in rows.iter().zip([13, 33, 22]) {
            state.times.insert(row.path.clone(), time);
        }
        let mut shown = vec![];
        state.arrange(&rows, &mut shown, "");
        assert_eq!(shown, [1, 2, 0]);
        assert!(
            rows.iter()
                .all(|r| r.modified.is_empty() && !state.timestamp(r).is_empty())
        );
        state.scope = Scope::Files;
        state.arrange(&rows, &mut shown, "设计");
        assert_eq!(shown, [0]);
        state.order = (Sort::Name, false);
        state.arrange(&rows, &mut shown, "pLaN");
        assert_eq!(shown, [1, 0]);
        state.scope = Scope::Folders;
        state.arrange(&rows, &mut shown, "");
        assert_eq!(shown, [2]);
        state.leave();
        assert!(state.times.is_empty() && !state.ready());
    }
}
