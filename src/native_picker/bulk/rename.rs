//! Workspace-sized batch rename review. Keep row identity tied to the original
//! request index even when narrowing the preview to conflicts.
use super::*;
use crate::native_picker::{appearance::CONTROL, view::item_count};
mod controls;
mod table;

const ROW: f32 = 30.;
const MAX_WIDTH: f32 = 1440.;
const MAX_HEIGHT: f32 = 960.;

pub(super) struct Review {
    pub(super) pending: bool,
    pub(super) list_focus: FocusHandle,
    scope: FocusHandle,
    cancel: FocusHandle,
    commit: FocusHandle,
    scroll: ListState,
    conflicts: Vec<usize>,
    cursor: Option<usize>,
    only_conflicts: bool,
    wrap: bool,
    expanded: bool,
    collapsed: bool,
    multiple_folders: bool,
    max_height: f32,
}

fn preferred_height(paths: &[String], multiple_folders: bool) -> f32 {
    use unicode_width::UnicodeWidthStr;
    const FORM: f32 = 280.;
    const MIN_HEIGHT: f32 = 520.;
    if paths.len() >= 23 {
        return MAX_HEIGHT;
    }
    let rows: f32 = paths
        .iter()
        .map(|p| {
            let name = Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(p);
            // About 68 Latin glyphs fit in a default column. This estimate only
            // affects the preferred height, GPUI measures each visible row.
            let extra = UnicodeWidthStr::width(name).saturating_sub(1) / 68;
            ROW + (extra + usize::from(multiple_folders)) as f32 * LINE
        })
        .sum();
    (FORM + rows).clamp(MIN_HEIGHT, MAX_HEIGHT)
}

impl Review {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            pending: false,
            list_focus: cx.focus_handle(),
            scope: cx.focus_handle(),
            cancel: cx.focus_handle(),
            commit: cx.focus_handle(),
            scroll: ListState::new(0, ListAlignment::Top, px(ROW * 3.)),
            conflicts: vec![],
            cursor: None,
            only_conflicts: false,
            wrap: true,
            expanded: false,
            collapsed: false,
            multiple_folders: false,
            max_height: MAX_HEIGHT,
        }
    }

    pub(super) fn configure(&mut self, paths: &[String]) {
        let parent = paths.first().and_then(|path| Path::new(path).parent());
        self.multiple_folders = paths.iter().any(|path| Path::new(path).parent() != parent);
        // Leave space for wrapping and the editor on a small batch. Base this
        // on the immutable input so typing never makes the sheet jump.
        self.max_height = preferred_height(paths, self.multiple_folders);
    }

    fn source(&self, position: usize) -> Option<usize> {
        if self.only_conflicts {
            self.conflicts.get(position).copied()
        } else {
            Some(position)
        }
    }

    fn position(&self, index: usize) -> Option<usize> {
        if self.only_conflicts {
            self.conflicts.binary_search(&index).ok()
        } else {
            (index < self.scroll.item_count()).then_some(index)
        }
    }

    pub(super) fn refresh(&mut self, report: &Report) {
        let was_filtered = self.only_conflicts;
        self.conflicts = report
            .lines
            .iter()
            .enumerate()
            .filter_map(|(index, row)| row.issue.is_some().then_some(index))
            .collect();
        self.only_conflicts &= !self.conflicts.is_empty();
        let n = if self.only_conflicts {
            self.conflicts.len()
        } else {
            report.lines.len()
        };
        let remap = was_filtered || self.scroll.item_count() != n;
        if remap {
            self.scroll.reset_with_uniform_height(n, px(ROW));
        } else {
            // Preserve the user's scroll anchor while adjusting the rules.
            self.scroll.remeasure();
        }
        if remap && let Some(index) = self.cursor {
            if self.position(index).is_none() {
                self.cursor = report.next_issue(Some(index), false);
            }
            if let Some(cursor) = self.cursor {
                self.select(cursor);
            }
        }
    }

    pub(super) fn invalidate_row(&self, index: usize) {
        if let Some(pos) = self.position(index) {
            self.scroll.remeasure_items(pos..pos + 1);
        }
    }

    pub(super) fn select(&mut self, index: usize) {
        if let Some(pos) = self.position(index) {
            self.cursor = Some(index);
            // Offscreen row heights are estimates. Scrolling by their pixel
            // sum can miss a distant wrapped name entirely. Anchor by index
            // unless this row is already measured and inside the viewport.
            let bounds = self.scroll.viewport_bounds();
            if let Some(row) = self.scroll.bounds_for_item(pos)
                && row.size.height <= bounds.size.height
                && row.top() < bounds.bottom()
                && row.bottom() > bounds.top()
            {
                if row.top() < bounds.top() || row.bottom() > bounds.bottom() {
                    self.scroll.scroll_to_reveal_item(pos);
                }
                return;
            }
            self.scroll.scroll_to(ListOffset {
                item_ix: pos,
                offset_in_item: px(0.),
            });
        }
    }

    fn navigate(&mut self, key: &str) -> bool {
        let n = self.scroll.item_count();
        if n == 0 {
            return false;
        }
        let current = self.cursor.and_then(|i| self.position(i));
        let page =
            (f32::from(self.scroll.viewport_bounds().size.height) / ROW - 1.).max(1.) as usize;
        let pos = match key {
            "up" => current.unwrap_or(1).saturating_sub(1),
            "down" => current.map_or(0, |x| x + 1),
            "pageup" => current.unwrap_or(page).saturating_sub(page),
            "pagedown" => current.unwrap_or(0) + page,
            "home" => 0,
            "end" => n - 1,
            _ => return false,
        };
        if let Some(index) = self.source(pos.min(n - 1)) {
            self.select(index);
        }
        true
    }
}

impl State {
    fn can_review(&self) -> bool {
        !self.running && !self.review.pending && self.error.is_empty() && self.edit.is_none()
    }

    fn can_apply(&self) -> bool {
        self.can_review() && self.preview.as_ref().is_some_and(|r| r.plan.is_some())
    }

    fn dirty_rules(&self, cx: &App) -> bool {
        self.numbering != 0
            || self.sensitive
            || !self.preserve
            || self
                .fields
                .iter()
                .zip(["", "", "", "", "1", "3"])
                .any(|(field, default)| field.read(cx).value().as_ref() != default)
    }
}

impl Browser {
    fn reset_rules(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.running || self.bulk.edit.is_some() {
            return;
        }
        self.bulk.review.collapsed = false;
        self.bulk.numbering = 0;
        self.bulk.sensitive = false;
        self.bulk.preserve = true;
        for (f, initial) in self.bulk.fields.iter().zip(["", "", "", "", "1", "3"]) {
            f.update(cx, |s, cx| s.set_value(initial, w, cx));
        }
        self.inspect_bulk(cx);
        self.focus_input(&self.bulk.fields[0], w, cx);
    }

    fn cancel_row(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some((index, _)) = self.bulk.edit.take() {
            self.bulk.review.invalidate_row(index);
        }
        self.bulk.review.list_focus.focus(w, cx);
        cx.notify();
    }

    fn jump_conflict(&mut self, reverse: bool, cx: &mut Context<Self>) {
        if self.bulk.can_review()
            && let Some(report) = self.bulk.preview.as_ref()
            && let Some(index) = report.next_issue(self.bulk.review.cursor, reverse)
        {
            self.bulk.review.select(index);
            cx.notify();
        }
    }

    pub(super) fn rename_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if self.bulk.running {
            cx.stop_propagation();
            return;
        }
        let editing = self.bulk.edit.is_some();
        let list = self.bulk.review.list_focus.is_focused(w);
        let composing = self
            .bulk
            .fields
            .iter()
            .chain(self.bulk.edit.iter().map(|(_, f)| f))
            .any(|field| field.read(cx).is_composing());
        if composing {
            return;
        }
        match key {
            "escape" if !e.is_held => {
                if editing {
                    self.cancel_row(w, cx)
                } else {
                    self.close_bulk(w, cx)
                }
            }
            "tab" if !m.control && !m.alt => {
                if m.shift {
                    w.focus_prev(cx);
                } else {
                    w.focus_next(cx);
                }
                if !self.bulk.review.scope.contains_focused(w, cx) {
                    if m.shift {
                        let can_commit = if editing {
                            self.edit_error(cx).is_none()
                        } else {
                            self.bulk.can_apply()
                        };
                        let review = &self.bulk.review;
                        if can_commit {
                            review.commit.focus(w, cx)
                        } else {
                            review.cancel.focus(w, cx)
                        }
                    } else if let Some((_, f)) = &self.bulk.edit {
                        self.focus_input(f, w, cx);
                    } else if self.bulk.review.collapsed {
                        self.bulk.review.list_focus.focus(w, cx);
                    } else {
                        self.focus_input(&self.bulk.fields[0], w, cx);
                    }
                }
            }
            "f11" if !e.is_held && !m.modified() => {
                self.bulk.review.expanded = !self.bulk.review.expanded;
                cx.notify();
            }
            "f3" if !editing && !m.control && !m.alt => {
                if !e.is_held {
                    self.jump_conflict(m.shift, cx);
                }
            }
            "enter" if m.control && !editing && !m.alt && !m.shift => {
                if !e.is_held && self.bulk.can_apply() {
                    self.apply_bulk(w, cx);
                }
            }
            "f2" if editing && !e.is_held && !m.modified() => {
                if let Some((index, input)) = &self.bulk.edit {
                    let dir = self
                        .bulk
                        .preview
                        .as_ref()
                        .and_then(|r| r.lines.get(*index))
                        .is_some_and(|line| line.dir);
                    input.update(cx, |input, cx| {
                        input.focus(w, cx);
                        let range = ops::rename_range(&input.value(), dir, input.selected_range());
                        input.set_selected_range(range, cx);
                    });
                }
            }
            "f2" | "enter" if !editing && (list || key == "f2") && !m.modified() && !e.is_held => {
                let review = &self.bulk.review;
                if let Some(index) = review.cursor.or_else(|| review.source(0)) {
                    self.edit_exception(index, w, cx);
                }
            }
            _ if list && !editing && !m.modified() && self.bulk.review.navigate(key) => cx.notify(),
            _ if key == "enter" && e.is_held => {}
            _ => return,
        }
        w.prevent_default();
        cx.stop_propagation();
    }
}

fn interactive(button: Stateful<Div>, p: Palette, enabled: bool) -> Stateful<Div> {
    button
        .when(!enabled, |d| {
            d.opacity(0.46)
                .cursor_default()
                .on_mouse_down(MouseButton::Left, |_, w, cx| {
                    w.prevent_default();
                    cx.stop_propagation();
                })
        })
        .when(enabled, |d| {
            d.tab_index(0)
                .focus_visible(move |d| d.border_color(p.active))
                .active(move |d| d.opacity(0.76))
        })
}

fn quiet(
    id: &'static str,
    title: &'static str,
    icon: &'static str,
    p: Palette,
    enabled: bool,
) -> Stateful<Div> {
    interactive(
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(title)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(CONTROL))
            .min_w(px(CONTROL))
            .gap_1()
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .text_color(p.dim)
            .when(!icon.is_empty(), |d| d.child(glyph(icon)))
            .when(icon.is_empty(), |d| d.px_2().child(title))
            .when(enabled, |d| {
                d.hover(move |d| d.bg(p.over).text_color(p.ink))
            }),
        p,
        enabled,
    )
}

fn toggle(
    id: &'static str,
    label: &'static str,
    on: bool,
    p: Palette,
    enabled: bool,
) -> Stateful<Div> {
    let color = if on { p.active } else { p.dim };
    interactive(
        div()
            .id(id)
            .role(Role::CheckBox)
            .aria_label(label)
            .aria_toggled(on.into())
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .px_1()
            .h_7()
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .text_color(p.ink)
            .when(enabled, |d| d.hover(move |d| d.bg(p.over)))
            .child(
                glyph(if on { "\u{e73a}" } else { "\u{e739}" })
                    .text_size(px(BODY))
                    .text_color(color),
            )
            .child(label),
        p,
        enabled,
    )
}

impl Browser {
    pub(super) fn rename_overlay(
        &self,
        p: Palette,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let b = &self.bulk;
        let size = w.viewport_size();
        let expanded = b.review.expanded;
        let narrow = size.width < px(956.);
        let short = size.height < px(600.);
        let rules_visible = !b.review.collapsed && !(short && b.edit.is_some());
        let panel = div()
            .id("rename-sheet")
            .role(Role::Dialog)
            .aria_label(t("批量重命名", "Batch rename"))
            .track_focus(&b.review.scope)
            .tab_group()
            .size_full()
            .when(!expanded, |d| {
                d.max_w(px(if b.paths.len() <= 6 { 1260. } else { MAX_WIDTH }))
                    .max_h(px(b.review.max_height))
                    .rounded_lg()
                    .shadow_lg()
            })
            .when(!short, |d| d.py_4().gap_3())
            .when(short, |d| d.py_2().gap_2())
            .when(narrow, |d| d.px_3())
            .when(!narrow, |d| d.px_4())
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(META))
            .line_height(px(18.))
            .child(self.rename_header(p, narrow, cx))
            .when(rules_visible, |d| d.child(self.rename_rules(p, narrow, cx)))
            .child(self.review_table(p, cx))
            .child(if let Some((index, input)) = &b.edit {
                self.row_editor(*index, input, p, cx)
            } else {
                self.bulk_footer(p, b.can_apply(), cx)
            });
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .when(!expanded && !narrow, |d| d.px_8())
            .when(!expanded && narrow, |d| d.px_2())
            .when(!expanded && !short, |d| d.py_5())
            .when(!expanded && short, |d| d.py_1())
            .bg(black().opacity(0.4))
            .occlude()
            .child(panel)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_HEIGHT, preferred_height};
    #[test]
    fn panel_grows_for_long_names_and_caps_large_batches() {
        let four = vec!["file.txt".to_owned(); 4];
        let wrapped = vec!["一".repeat(180); 4];
        assert!(preferred_height(&four, false) > 396.);
        assert!(preferred_height(&wrapped, false) > preferred_height(&four, false));
        assert!(preferred_height(&wrapped, true) > preferred_height(&wrapped, false));
        assert_eq!(preferred_height(&vec!["a".into(); 1024], false), MAX_HEIGHT);
    }
}
