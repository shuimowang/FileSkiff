//! A shelf holds references, never copies of the user's files. All mutations
//! use revision-bound requests and keep the active folder's view independent.
use super::{
    view::{Palette, action, glyph, icon_button},
    *,
};
use gpui_component::tooltip::Tooltip;
mod review;

#[derive(Clone, Copy, PartialEq)]
enum Removal {
    All,
    Unavailable,
}

#[derive(PartialEq)]
struct Problem {
    id: u64,
    path: String,
    issue: String,
    reviewable: bool,
    missing: bool,
    size: Option<u64>,
    modified: Option<i64>,
}

#[derive(Default)]
pub(super) struct State {
    revision: u64,
    problems: Vec<Problem>,
    current: usize,
    confirm: Option<Removal>,
    review: Option<crate::shelf::Review>,
}
impl State {
    pub(super) fn reviewing(&self) -> bool {
        self.review.is_some() || self.confirm.is_some()
    }
}

// The shelf stores insertion order and stable revision-bound IDs. Reorder
// only the view, with a deterministic path tie-breaker for duplicate names.
pub(super) fn order_names(rows: &[Row], shown: &mut [usize], desc: bool) {
    let keys: Vec<_> = rows.iter().map(|r| r.name.to_lowercase()).collect();
    shown.sort_by(|&a, &b| {
        let order =
            crate::files::natural(&keys[a], &keys[b]).then_with(|| rows[a].path.cmp(&rows[b].path));
        if desc { order.reverse() } else { order }
    });
}
fn snapshot(value: Value, roots: &[String]) -> (State, Vec<Row>) {
    let revision = value["revision"].as_u64().unwrap_or_default();
    let mut problems = vec![];
    let mut rows = vec![];
    for item in value["items"].as_array().into_iter().flatten() {
        let (Some(id), Some(path)) = (item["id"].as_u64(), item["path"].as_str()) else {
            continue;
        };
        if !data::in_scope(path, roots) {
            continue;
        }
        if item["issue"].as_str().is_some_and(|s| !s.is_empty()) {
            problems.push(Problem {
                id,
                path: path.into(),
                issue: item["issue"].as_str().unwrap_or_default().to_owned(),
                reviewable: item["reviewable"] == true,
                missing: item["missing"] == true,
                size: item["size"].as_u64(),
                modified: item["modified"].as_i64(),
            });
            continue;
        }
        let mut row = Row::folder(path.to_owned());
        row.dir = item["isDir"] == true;
        row.shelf = Some((id, revision));
        row.bytes = item["size"].as_u64().unwrap_or_default();
        row.modified = data::ModifiedTime::from_ms(item["modified"].as_i64());
        rows.push(row);
    }
    (
        State {
            revision,
            problems,
            ..State::default()
        },
        rows,
    )
}

impl Browser {
    pub(super) fn is_shelf_panel(&self) -> bool {
        self.session.mode == Mode::Browse && self.source == "shelf"
    }
    pub(super) fn shelf_load(&mut self, ticket: u64, w: &mut Window, cx: &mut Context<Self>) {
        let roots = self.session.roots.clone();
        let refresh = self.refresh_ticket == Some(ticket);
        if !refresh {
            self.shelf_panel = State::default();
            self.rows.clear();
            cx.notify();
        }
        let work = cx.background_spawn(async move {
            crate::shelf::request(&json!({"action":"check"})).map(|v| snapshot(v, &roots))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |b, w, cx| {
                if !b.is_shelf_panel() || b.generation != ticket {
                    return;
                }
                // Keep the rendered list until a recheck completes, and
                // capture the latest user selection instead of the old one.
                if refresh {
                    b.refresh_ticket = None;
                    if !b.ready_for_refresh() {
                        b.dirty = true;
                        cx.notify();
                        return;
                    }
                    if let Ok((panel, rows)) = &result
                        && b.rows == *rows
                        && b.shelf_panel.problems == panel.problems
                        && b.shelf_panel.revision == panel.revision
                        && b.error.is_empty()
                    {
                        if b.dirty {
                            cx.notify()
                        }
                        return;
                    }
                    b.session.reveal = b.operation_paths();
                    b.restore_position = Some(selection::Position::capture(b));
                    b.generation = b.generation.wrapping_add(1);
                    b.error.clear();
                }
                b.busy = false;
                match result {
                    Ok((mut panel, rows)) => {
                        if let Some(old) = b.shelf_panel.problems.get(b.shelf_panel.current)
                            && let Some(i) = panel.problems.iter().position(|p| p.id == old.id)
                        {
                            panel.current = i;
                        }
                        b.rows = rows;
                        b.shelf_panel = panel;
                    }
                    Err(e) => {
                        b.rows.clear();
                        b.shelf_panel = State::default();
                        b.error = e;
                    }
                }
                b.refilter(w, cx);
                let reveal = std::mem::take(&mut b.session.reveal);
                let position = b.restore_position.take();
                b.restore_selection(reveal, position);
                cx.notify();
            });
        })
        .detach();
    }
    fn forget_shelf_items(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.ops.active() || self.busy {
            return;
        }
        let mut ids: Vec<_> = self.shelf_panel.problems.iter().map(|p| p.id).collect();
        if all {
            ids.extend(self.rows.iter().filter_map(|row| row.shelf.map(|s| s.0)));
        }
        self.shelf_panel.confirm = None;
        if ids.is_empty() {
            return;
        }
        let args = json!({"action":"remove","ids":ids,"revision":self.shelf_panel.revision});
        self.mutate_shelf(args, false, cx)
    }
    pub(super) fn add_to_shelf(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        if paths.is_empty() || self.session.mode != Mode::Browse {
            return;
        }
        if paths
            .iter()
            .any(|p| !data::in_scope(p, &self.session.roots))
        {
            self.notify_operation(
                t(
                    "文件不在指定范围内。",
                    "File is outside the selected scope.",
                )
                .into(),
                true,
                cx,
            );
            return;
        }
        self.mutate_shelf(json!({"action":"add","paths":paths}), true, cx)
    }

    pub(super) fn shelf_dismiss_confirmation(&mut self) -> bool {
        self.shelf_panel.confirm.take().is_some() || self.shelf_panel.review.take().is_some()
    }

    // A reference can point outside the folders currently watched. Confirm
    // its identity on explicit Open even if no change notification arrived.
    pub(super) fn open_shelf_reference(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.busy || self.selected.len() != 1 {
            return;
        }
        let Some(row) = self.at().filter(|row| row.shelf.is_some()) else {
            return;
        };
        let selection = row.shelf;
        let path = row.path.clone();
        let folder = row.dir;
        let args = json!({"shelf":self.shelf_request()});
        let captured = path.clone();
        self.saving = true;
        cx.notify();
        let task = cx.background_spawn(async move {
            // Release the check handles before the destination application
            // needs to open the file for writing.
            crate::shelf::hold(&args, &[captured]).map(drop)
        });
        cx.spawn_in(w, async move |this, cx| {
            let verified = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.saving = false;
                cx.notify();
                if let Err(e) = verified {
                    s.notify_operation(e, true, cx);
                    s.refresh_preserving(w, cx);
                    return;
                }
                if !s.is_shelf_panel()
                    || s.selected.len() != 1
                    || !s
                        .at()
                        .is_some_and(|row| row.shelf == selection && row.path == path)
                {
                    return;
                }
                if folder {
                    s.go(path, w, cx)
                } else if s.can_extract() {
                    s.browse_archive(w, cx)
                } else {
                    s.open_file(path, w, cx)
                }
            });
        })
        .detach();
    }
    pub(super) fn shelf_changed(&self, batch: &watch::Batch) -> bool {
        self.rows
            .iter()
            .map(|row| row.path.as_str())
            .chain(self.shelf_panel.problems.iter().map(|p| p.path.as_str()))
            .any(|path| {
                Path::new(path)
                    .parent()
                    .and_then(|parent| batch.get(&files::path_key(parent)))
                    .is_some_and(|changed| changed.affects(path))
            })
    }
    pub(super) fn shelf_header(&self, p: Palette, cx: &Context<Self>) -> Div {
        let issues = self.shelf_panel.problems.len();
        let count = self.rows.len() + issues;
        let mut head = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(30.))
            .flex_none()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .child(glyph("\u{e7b8}").text_color(p.active))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("暂存", "Shelf")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(super::view::item_count(count)),
            );
        if !self.busy && !self.ops.active() && !self.saving {
            head = head.child(
                icon_button("check-shelf", "\u{e72c}", p)
                    .tooltip(|w, cx| {
                        Tooltip::new(t("重新检查暂存项", "Check shelf items")).build(w, cx)
                    })
                    .on_click(cx.listener(|b, _, w, cx| {
                        cx.stop_propagation();
                        b.refresh_preserving(w, cx)
                    })),
            );
            if count > 0 {
                head = head.child(
                    icon_button("clear-shelf", "\u{e75c}", p)
                        .tooltip(|w, cx| {
                            Tooltip::new(t(
                                "清空暂存，不删除原文件",
                                "Clear shelf without deleting source files",
                            ))
                            .build(w, cx)
                        })
                        .on_click(cx.listener(|b, _, _, cx| {
                            cx.stop_propagation();
                            b.shelf_panel.review = None;
                            b.shelf_panel.confirm = if b.shelf_panel.confirm == Some(Removal::All) {
                                None
                            } else {
                                Some(Removal::All)
                            };
                            cx.notify();
                        })),
                );
            }
        }
        head = head.child(
            icon_button("close-shelf", "\u{e711}", p)
                .tooltip(crate::native_picker::view::hint(
                    t("收起暂存栏", "Hide shelf"),
                    "F3",
                ))
                .on_click(cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(PaneEvent::Shelf)
                })),
        );
        let mut section = div().flex().flex_col().flex_none().child(head);
        if let Some(removal) = self.shelf_panel.confirm {
            let all = removal == Removal::All;
            let count = if all { count } else { issues };
            let message = if all {
                crate::i18n::fmt!("清空全部 {count} 条引用？原文件会保留。","Clear all {count} references? Source files will be kept.";count)
            } else {
                crate::i18n::fmt!("移除 {count} 条失效引用？原文件会保留。","Remove {count} unavailable references? The original items will be kept.";count)
            };
            section = section.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_2()
                    .bg(p.group)
                    .p_3()
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .child(message)
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .justify_end()
                            .gap_2()
                            .child(action("abort", t("取消", "Cancel"), p, false).on_click(
                                cx.listener(|b, _, _, cx| {
                                    cx.stop_propagation();
                                    b.shelf_panel.confirm = None;
                                    cx.notify();
                                }),
                            ))
                            .child(
                                action(
                                    "clear",
                                    if all {
                                        t("清空暂存", "Clear shelf")
                                    } else {
                                        t("移除", "Remove")
                                    },
                                    p,
                                    true,
                                )
                                .on_click(cx.listener(
                                    move |b, _, _, cx| {
                                        cx.stop_propagation();
                                        b.forget_shelf_items(all, cx)
                                    },
                                )),
                            ),
                    ),
            );
        } else if let Some(problem) = self.shelf_panel.problems.get(self.shelf_panel.current) {
            section = section.child(self.problem_panel(problem, p, cx));
        } else if !self.rows.is_empty() {
            section = section.child(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(p.dim)
                    .px_3()
                    .py_2()
                    .child(t(
                        "拖入只添加引用。拖出复制，按住 Shift 移动。",
                        "Drop to collect references. Drag out to copy, or hold Shift to move.",
                    )),
            );
        }
        section
    }
    pub(super) fn shelf_empty(&self, p: Palette) -> Div {
        if !self.shelf_panel.problems.is_empty() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .p_3()
                .text_size(px(12.))
                .text_center()
                .text_color(p.dim)
                .child(t("请先核对上方的变更", "Review the changes above"))
                .child(t(
                    "确认前，异常项目不会参与文件操作。",
                    "Changed items stay out of file operations until reviewed.",
                ));
        }
        div()
            .flex()
            .flex_1()
            .items_center()
            .justify_center()
            .p_3()
            .child(
                div()
                    .w_full()
                    .max_w(px(340.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .px_3()
                    .child(
                        glyph("\u{e7b8}")
                            .text_size(px(28.))
                            .text_color(p.subtle)
                            .mb_1(),
                    )
                    .child(
                        div()
                            .text_center()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("拖动文件或文件夹到这里", "Drop files or folders here")),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_center()
                            .text_color(p.dim)
                            .child(t(
                                "这里只保存引用，移除不会删除原文件。",
                                "Only references are kept. Removing one keeps the original.",
                            )),
                    ),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::{json, snapshot};
    #[test]
    fn stale_or_out_of_scope_references_are_never_actionable() {
        let (state, rows) = snapshot(
            json!({"revision":5,"items":[
                {"id":2,"path":r"D:\demo\keep.txt","isDir":false,"size":4},
                {"id":3,"path":r"D:\demo\missing","issue":"unavailable"},
                {"id":4,"path":r"D:\outside"}
            ]}),
            &[r"D:\demo".to_owned()],
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].shelf, Some((2, 5)));
        assert_eq!(
            state.problems.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![3]
        );
        assert!(!state.problems[0].reviewable);
    }
}
