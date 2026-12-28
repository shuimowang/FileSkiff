//! Per-pane navigation history. Jumping past several entries only loads the destination.
use super::view::{Palette, glyph, hint};
use super::*;

pub(super) struct HistoryMenu {
    cursor: usize,
    scroll: ScrollHandle,
}

fn take_visit<T>(from: &mut Vec<T>, to: &mut Vec<T>, current: T, steps: usize) -> Option<T> {
    if steps == 0 || steps > from.len() {
        return None;
    }
    to.push(current);
    to.extend(from.drain(from.len() - steps + 1..).rev());
    from.pop()
}

impl Browser {
    pub(super) fn show_history(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.history_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.is_shelf_panel()
            || (self.back.is_empty() && self.forward.is_empty())
            || self.creating
            || self.saving
            || self.overwrite.is_some()
            || self.ops.modal()
        {
            return;
        }
        self.focus.focus(w, cx);
        self.history_menu = Some(HistoryMenu {
            cursor: 0,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
    }

    fn visit_at(&self, i: usize) -> Option<&Visit> {
        if i < self.back.len() {
            self.back.iter().rev().nth(i)
        } else {
            self.forward.iter().rev().nth(i - self.back.len())
        }
    }

    fn jump_history(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.history_menu = None;
        let delta = if i < self.back.len() {
            -((i + 1) as isize)
        } else {
            (i - self.back.len() + 1) as isize
        };
        self.visit_history(delta, w, cx);
        cx.notify();
    }

    /// Only transfer history entries after a directory has been successfully
    /// enumerated. Interrupted or failed visits leave both stacks untouched.
    pub(super) fn visit_history(&mut self, delta: isize, w: &mut Window, cx: &mut Context<Self>) {
        self.history_menu = None;
        let Some(index) = delta.unsigned_abs().checked_sub(1) else {
            self.address.clear();
            cx.notify();
            return;
        };
        let source = if delta < 0 { &self.back } else { &self.forward };
        let Some(target) = source.iter().rev().nth(index) else {
            return;
        };
        if target.source.is_empty() {
            self.load_known(target.path.clone(), target.selection.clone(), delta, w, cx);
        } else {
            self.commit_history(delta, None, w, cx);
        }
    }
    pub(super) fn commit_history(
        &mut self,
        delta: isize,
        listing: Option<data::Listing>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.visit(cx);
        let steps = delta.unsigned_abs();
        let visit = if delta < 0 {
            take_visit(&mut self.back, &mut self.forward, current, steps)
        } else {
            take_visit(&mut self.forward, &mut self.back, current, steps)
        };
        if let Some(visit) = visit {
            self.change_location(visit, true, listing, w, cx);
        }
    }

    pub(super) fn history_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let count = self.back.len() + self.forward.len();
        if count == 0 {
            self.history_menu = None;
            cx.notify();
            return;
        }
        let Some(menu) = &mut self.history_menu else {
            return;
        };
        let i = menu.cursor;
        match e.keystroke.key.as_str() {
            "escape" | "down" if e.keystroke.modifiers.alt || e.keystroke.key == "escape" => {
                self.history_menu = None;
                self.focus.focus(w, cx);
                cx.notify();
                return;
            }
            "enter" if !e.is_held => return self.jump_history(i, w, cx),
            "down" => menu.cursor = (i + 1) % count,
            "up" => menu.cursor = (i + count - 1) % count,
            "home" => menu.cursor = 0,
            "end" => menu.cursor = count - 1,
            _ => return,
        }
        menu.scroll.scroll_to_item(menu.cursor);
        cx.notify();
    }

    pub(super) fn history_popup(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.history_menu.as_ref()?;
        let mut list = div()
            .id("visit-list")
            .max_h(px(332.))
            .overflow_y_scroll()
            .track_scroll(&menu.scroll)
            .flex()
            .flex_col()
            .gap_1();
        for i in 0..self.back.len() + self.forward.len() {
            let entry = self.visit_at(i)?;
            let title = match entry.source.as_str() {
                "search" => format!("{}  {}", t("全盘搜索", "Search all drives"), entry.filter),
                "bin" => t("回收站", "Recycle Bin").to_owned(),
                "recent" => t("最近", "Recent").to_owned(),
                _ => Path::new(&entry.path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&entry.path)
                    .to_owned(),
            };
            let path = entry.path.clone();
            let is_back = i < self.back.len();
            let button = div()
                .id(("visit", i))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .h(px(46.))
                .flex_none()
                .rounded_md()
                .cursor_pointer()
                .when(menu.cursor == i, |d| d.bg(p.soft))
                .hover(move |d| d.bg(p.over))
                .child(
                    glyph(if is_back { "\u{e72b}" } else { "\u{e72a}" })
                        .text_color(p.active)
                        .text_size(px(13.)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_color(p.ink)
                                .text_size(px(13.))
                                .child(title),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(p.dim)
                                .child(path.clone()),
                        ),
                )
                .tooltip(hint(path.clone(), ""))
                .on_click(cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    s.jump_history(i, w, cx);
                }))
                .when(
                    self.session.mode == Mode::Browse && entry.source.is_empty(),
                    |d| {
                        d.on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |s, _, _, cx| {
                                cx.stop_propagation();
                                s.history_menu = None;
                                cx.emit(PaneEvent::OpenTab(path.clone()));
                                cx.notify();
                            }),
                        )
                    },
                );
            list = list.child(button);
        }
        let panel = div()
            .id("history-popup")
            .w(px(360.))
            .max_w_full()
            .p_2()
            .rounded_lg()
            .bg(p.group)
            .border_1()
            .border_color(p.edge)
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                s.history_menu = None;
                cx.notify();
                cx.stop_propagation();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(12.))
                    .px_2()
                    .py_1()
                    .text_color(p.dim)
                    .child(t("浏览记录", "Folder history"))
                    .child(keys::label(cx, keys::Scope::Main, "Alt+↓")),
            )
            .child(list);
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(40.))
                .pl(px(self.history_origin.max(6.)))
                .pr_2()
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::take_visit;
    #[test]
    fn skipping_entries_preserves_both_stacks_and_rejects_stale_indices() {
        let (mut past, mut next) = (vec![1, 2, 3, 4], vec![6]);
        assert_eq!(take_visit(&mut past, &mut next, 5, 3), Some(2));
        assert_eq!(
            (past.as_slice(), next.as_slice()),
            (&[1][..], &[6, 5, 4, 3][..])
        );
        assert_eq!(take_visit(&mut next, &mut past, 2, 5), None);
        assert_eq!(take_visit(&mut next, &mut past, 2, 3), Some(5));
        assert_eq!((past, next), (vec![1, 2, 3, 4], vec![6]));
    }
}
