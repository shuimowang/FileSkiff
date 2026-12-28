//! In-window reader. A single selection traverses the live sorted view, while
//! multiple selections make a private sequence in display order. The Browser
//! defers directory refreshes until we hand back focus.
use super::{
    inspector::Inspector,
    view::{Palette, action, icon_button},
    *,
};
use gpui_component::tooltip::Tooltip;

pub(super) struct Closed;
impl EventEmitter<Closed> for Viewer {}
pub(super) struct Viewer {
    browser: Entity<Browser>,
    content: Entity<Inspector>,
    focus: FocusHandle,
    subset: Vec<usize>,
    pos: usize,
    len: usize,
    row: Row,
    large: bool,
    status: String,
    detached: bool,
}

fn sequence(
    shown: &[usize],
    selected: &BTreeSet<usize>,
    cursor: usize,
) -> (Vec<usize>, usize, usize) {
    if selected.len() <= 1 {
        return (vec![], cursor, shown.len());
    }
    let subset: Vec<_> = shown
        .iter()
        .enumerate()
        .filter_map(|(i, row)| selected.contains(row).then_some(i))
        .collect();
    let pos = subset.binary_search(&cursor).unwrap_or(0);
    let len = subset.len();
    (subset, pos, len)
}

impl Viewer {
    pub(super) fn open(
        browser: Entity<Browser>,
        inspector: &Entity<Inspector>,
        w: &mut Window,
        cx: &mut App,
    ) -> Option<Entity<Self>> {
        let pane = browser.read(cx);
        let cursor = pane.cursor?;
        if pane.busy || pane.source == "bin" || pane.at().is_none() {
            return None;
        }
        let (subset, pos, len) = sequence(&pane.shown, &pane.selected, cursor);
        if len == 0 {
            return None;
        }
        let row = pane.rows[pane.shown[subset.get(pos).copied().unwrap_or(pos)]].clone();
        let roots = pane.session.roots.clone();
        let dark = pane.session.dark;
        let autoplay = pane.session.options.autoplay;
        let player = inspector.update(cx, |i, cx| i.handoff(&row, cx));
        browser.update(cx, |b, _| b.reading = true);
        Some(cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(w, cx);
            let content = cx.new(|cx| {
                let mut i = Inspector::new_full(dark, roots, cx);
                i.archive_hint = true;
                i.begin_full(row.clone(), player, autoplay, cx);
                i
            });
            Self {
                browser,
                content,
                focus,
                subset,
                pos,
                len,
                row,
                large: false,
                status: String::new(),
                detached: false,
            }
        }))
    }
    fn jump(&mut self, next: usize, w: &mut Window, cx: &mut Context<Self>) {
        if next >= self.len || next == self.pos || self.block_close(cx) {
            return;
        }
        let b = self.browser.read(cx);
        let index = self.subset.get(next).copied().unwrap_or(next);
        let Some(row) = b.shown.get(index).and_then(|i| b.rows.get(*i)) else {
            return;
        };
        self.row = row.clone();
        self.pos = next;
        self.status.clear();
        self.focus.focus(w, cx);
        self.content
            .update(cx, |i, cx| i.show(Some(self.row.clone()), 1, cx));
        cx.notify();
    }
    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.content.read(cx).editing()
    }
    pub(super) fn block_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.content.update(cx, |i, cx| i.block_close(cx))
    }
    pub(super) fn inspector(&self) -> Entity<Inspector> {
        self.content.clone()
    }
    pub(super) fn close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.block_close(cx) {
            return;
        }
        self.content.update(cx, |i, cx| i.show(None, 0, cx));
        self.browser.update(cx, |b, cx| {
            b.reading = false;
            if self.subset.is_empty()
                && b.cursor != Some(self.pos)
                && b.shown
                    .get(self.pos)
                    .and_then(|i| b.rows.get(*i))
                    .is_some_and(|r| r.path == self.row.path)
            {
                b.select(self.pos, false, false, w, cx);
            }
            b.focus.focus(w, cx);
            cx.notify();
        });
        cx.emit(Closed);
    }
    fn advanced(&mut self, cx: &mut Context<Self>) {
        if self.block_close(cx) {
            return;
        }
        self.content.update(cx, |i, cx| i.pause_media(cx));
        let r = &self.row;
        let args = json!({"items":[r.preview_item()],"index":0,
            "source":crate::desktop_look::Source::capture(0)});
        if self.detached {
            return;
        }
        self.detached = true;
        let roots = self.browser.read(cx).session.roots.clone();
        let task = cx
            .background_executor()
            .spawn(async move { crate::desktop_look::native(&args, &roots) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.detached = false;
                if let Err(e) = result {
                    s.status = e;
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn copy(&mut self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.row.path.clone()));
        self.status = t("路径已复制", "Path copied").into();
        cx.notify();
    }
    pub(super) fn appearance(&mut self, dark: bool, cx: &mut Context<Self>) {
        self.content.update(cx, |v, cx| v.set_dark(dark, cx));
        cx.notify();
    }
    pub(super) fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(event) = self.content.read(cx).preview_event(e, w, cx) else {
            return;
        };
        let e = event.as_ref();
        if self.content.update(cx, |i, cx| i.full_key(e, w, cx)) {
            return;
        }
        cx.stop_propagation();
        let m = e.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift {
            return;
        }
        match e.keystroke.key.as_str() {
            "escape" | "space" if !e.is_held => self.close(w, cx),
            "left" | "up" => self.jump(self.pos.saturating_sub(1), w, cx),
            "right" | "down" => self.jump(self.pos + 1, w, cx),
            "home" => self.jump(0, w, cx),
            "end" => self.jump(self.len - 1, w, cx),
            "f11" if !e.is_held => {
                self.large = !self.large;
                cx.notify();
            }
            _ => {}
        }
    }
}
fn tool(
    id: &'static str,
    icon: &'static str,
    tip: &'static str,
    key: &'static str,
    p: Palette,
) -> Stateful<Div> {
    let scope = if id == "dismiss" {
        keys::Scope::Main
    } else {
        keys::Scope::Preview
    };
    icon_button(id, icon, p).tooltip(view::hint_in(scope, tip, key))
}
impl Render for Viewer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.browser.read(cx).session.dark);
        let head = div()
            .flex()
            .items_center()
            .gap_1()
            .h(px(44.))
            .px_3()
            .flex_none()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .child(
                tool("prev", "\u{e76b}", t("上一项", "Previous item"), "← / ↑", p)
                    .when(self.pos == 0, |d| d.opacity(0.35))
                    .on_click(cx.listener(|s, _, w, cx| s.jump(s.pos.saturating_sub(1), w, cx))),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .flex_none()
                    .text_color(p.dim)
                    .child(format!("{} / {}", self.pos + 1, self.len)),
            )
            .child(
                tool("next", "\u{e76c}", t("下一项", "Next item"), "→ / ↓", p)
                    .when(self.pos + 1 == self.len, |d| d.opacity(0.35))
                    .on_click(cx.listener(|s, _, w, cx| s.jump(s.pos + 1, w, cx))),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(p.edge).ml_1())
            .child(
                div()
                    .id("preview-title")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px_2()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.row.name.clone())
                    .tooltip(view::hint(self.row.name.clone(), "")),
            )
            .child(
                tool("path", "\u{e71b}", t("复制路径", "Copy path"), "", p)
                    .on_click(cx.listener(|s, _, _, cx| s.copy(cx))),
            )
            .child(
                tool(
                    "expand",
                    if self.large { "\u{e73f}" } else { "\u{e740}" },
                    t("切换全屏预览", "Toggle full view"),
                    "F11",
                    p,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    s.large = !s.large;
                    cx.notify()
                })),
            )
            .child(
                tool(
                    "dismiss",
                    "\u{e711}",
                    t("关闭预览", "Close preview"),
                    "Esc / Space",
                    p,
                )
                .on_click(cx.listener(|s, _, w, cx| s.close(w, cx))),
            );
        let foot = div()
            .flex()
            .items_center()
            .gap_3()
            .h(px(44.))
            .px_4()
            .flex_none()
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.divider)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .id("preview-path")
                    .text_size(px(12.))
                    .tooltip(view::hint(self.row.path.clone(), ""))
                    .text_color(if self.status.is_empty() {
                        p.dim
                    } else {
                        p.active
                    })
                    .child(if self.status.is_empty() {
                        self.row.path.clone()
                    } else {
                        self.status.clone()
                    }),
            )
            .child(
                action(
                    "advanced",
                    t("独立窗口预览", "Preview in new window"),
                    p,
                    false,
                )
                .border_0()
                .bg(p.chrome)
                .text_color(p.active)
                .px_2()
                .gap_2()
                .child(view::glyph("\u{e8a7}").text_size(px(12.)))
                .tooltip(|w, cx| {
                    Tooltip::new(t(
                        "在独立窗口中继续查看此文件",
                        "View this file in a separate window",
                    ))
                    .build(w, cx)
                })
                .on_click(cx.listener(|s, _, _, cx| s.advanced(cx))),
            );
        div()
            .id("quick-view")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x02070f99))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .text_color(p.ink)
                    .text_size(px(13.))
                    .line_height(px(19.))
                    .bg(p.bg)
                    .overflow_hidden()
                    .when(self.large, |d| d.size_full())
                    .when(!self.large, |d| {
                        d.w(relative(0.93))
                            .h(relative(0.93))
                            .max_w(px(1320.))
                            .border_1()
                            .border_color(p.edge)
                            .rounded_xl()
                            .shadow_lg()
                    })
                    .child(head)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(self.content.clone()),
                    )
                    .child(foot),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::sequence;
    #[test]
    fn sequence_uses_display_order_without_copying_a_large_directory() {
        let order = [4, 1, 6, 0, 2, 3, 5];
        assert_eq!(
            sequence(&order, &[0, 1, 4].into(), 3),
            (vec![0, 1, 3], 2, 3)
        );
        assert_eq!(sequence(&order, &[5].into(), 6), (vec![], 6, 7));
    }
}
