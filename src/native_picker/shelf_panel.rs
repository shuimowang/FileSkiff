//! A shelf holds references, never copies of the user's files. All mutations
//! use revision-bound requests and keep the active folder's view independent.
use super::{
    view::{Palette, action, glyph, icon_button},
    *,
};
use gpui_component::tooltip::Tooltip;

#[derive(Default)]
pub(super) struct State {
    revision: u64,
    unavailable: Vec<u64>,
    confirm: bool,
}

fn snapshot(value: Value, roots: &[String]) -> (State, Vec<Row>) {
    let revision = value["revision"].as_u64().unwrap_or_default();
    let mut unavailable = vec![];
    let mut rows = vec![];
    for item in value["items"].as_array().into_iter().flatten() {
        let (Some(id), Some(path)) = (item["id"].as_u64(), item["path"].as_str()) else {
            continue;
        };
        if !data::in_scope(path, roots) {
            continue;
        }
        if item["issue"].as_str().is_some_and(|s| !s.is_empty()) {
            unavailable.push(id);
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
            unavailable,
            confirm: false,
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
        self.shelf_panel = State::default();
        self.rows.clear();
        cx.notify();
        let work = cx.background_spawn(async move {
            crate::shelf::request(&json!({"action":"check"})).map(|v| snapshot(v, &roots))
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |b, w, cx| {
                if !b.is_shelf_panel() || b.generation != ticket {
                    return;
                }
                b.busy = false;
                match result {
                    Ok((panel, rows)) => {
                        b.rows = rows;
                        b.shelf_panel = panel;
                    }
                    Err(e) => b.error = e,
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
        let mut ids = self.shelf_panel.unavailable.clone();
        if all {
            ids.extend(self.rows.iter().filter_map(|row| row.shelf.map(|s| s.0)));
        }
        self.shelf_panel.confirm = false;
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
    pub(super) fn shelf_header(&self, p: Palette, cx: &Context<Self>) -> Div {
        let issues = self.shelf_panel.unavailable.len();
        let count = self.rows.len() + issues;
        let opening = self.shelf_panel.confirm;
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
        if !self.busy && !self.ops.active() {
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
                            b.shelf_panel.confirm = !b.shelf_panel.confirm;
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
        if opening {
            section=section.child(div().flex().flex_col().flex_none().gap_2().bg(p.group).p_3().text_size(px(13.)).line_height(px(19.))
                .child(crate::i18n::fmt!("清空全部 {count} 条引用？原文件会保留。","Clear all {count} references? Source files will be kept.";count))
                .child(div().flex().flex_wrap().justify_end().gap_2()
                    .child(action("abort",t("取消","Cancel"),p,false)
                        .on_click(cx.listener(|b,_,_,cx|{cx.stop_propagation();b.shelf_panel.confirm=false;cx.notify();})))
                    .child(action("clear",t("清空暂存","Clear shelf"),p,true)
                        .on_click(cx.listener(|b,_,_,cx|{cx.stop_propagation();b.forget_shelf_items(true,cx)})))));
        } else if issues != 0 {
            section=section.child(div().flex().flex_wrap().items_center().gap_2().bg(p.group).px_3().py_2().text_size(px(12.)).line_height(px(18.)).text_color(p.danger)
                .child(div().flex_1().min_w(px(100.)).child(crate::i18n::fmt!("{issues} 项已变化或不可用","{issues} changed or unavailable";issues)))
                .child(action("remove-stale",t("移除失效引用","Remove stale references"),p,false)
                    .on_click(cx.listener(|b,_,_,cx|{cx.stop_propagation();b.forget_shelf_items(false,cx)}))));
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
        assert_eq!(state.unavailable, vec![3]);
    }
}
