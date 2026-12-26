use super::*;
use crate::native_picker::{
    keys::Scope,
    view::{command_icon, hint_in},
};
use gpui_component::{input::Input, scroll::Scrollbar, tooltip::Tooltip};

const ROW: f32 = 26.;
const COL: f32 = 120.;
const GUTTER: f32 = 62.;

fn visible_columns(x: f32, viewport: f32, n: usize) -> std::ops::Range<usize> {
    let first = ((x / COL).floor() as usize).saturating_sub(1).min(n);
    let last = (((x + viewport.max(1.)) / COL).ceil() as usize + 2).min(n);
    first..last.max(first)
}

impl Inspector {
    pub(in super::super) fn pick_cell(
        &mut self,
        cell: Cell,
        extend: bool,
        center: bool,
        cx: &mut Context<Self>,
    ) {
        let (Some(reader), Some(grid)) = (&self.full, &self.page.grid) else {
            return;
        };
        let Some((y, x)) = grid.index(cell) else {
            self.grid.note =
                Some(t("单元格不可用或已隐藏。", "Cell unavailable or hidden.").into());
            cx.notify();
            return;
        };
        if !extend || self.grid.anchor.is_none() {
            self.grid.anchor = Some(cell);
        }
        self.grid.focus = Some(cell);
        self.grid.note = None;
        self.copied = false;
        if center {
            reader
                .lines
                .scroll_to_item_strict(y, ScrollStrategy::Center)
        } else {
            reader.lines.scroll_to_item(y, ScrollStrategy::Nearest)
        }
        let state = reader.lines.0.borrow();
        let scroll = &state.base_handle;
        let width = f32::from(scroll.bounds().size.width).max(GUTTER + COL);
        let first = -f32::from(scroll.offset().x);
        let left = x as f32 * COL;
        let right = left + COL;
        let visible = width - GUTTER;
        let offset = if center {
            left + COL / 2. - visible / 2.
        } else if first > left {
            left
        } else if right > first + visible {
            right - visible
        } else {
            first
        };
        let max = (grid.cols.len() as f32 * COL - visible).max(0.);
        scroll.set_offset(point(px(-offset.clamp(0., max)), scroll.offset().y));
        cx.notify();
    }
    fn move_block(&mut self, right: bool, cx: &mut Context<Self>) {
        let Some(g) = self.page.grid.as_ref() else {
            return;
        };
        let current = self.grid.requested.unwrap_or(g.start);
        let start = if right {
            current + BLOCK
        } else {
            current.saturating_sub(BLOCK)
        };
        if start != current && start < g.total {
            self.query_sheet(Read::Rows(start, Target::Top), cx);
        }
    }
    pub(in super::super) fn grid_key(
        &mut self,
        key: &str,
        m: Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(grid) = self.page.grid.as_ref() else {
            return false;
        };
        if m.alt && !m.control && matches!(key, "pagedown" | "pageup") {
            self.move_block(key == "pagedown", cx);
            return true;
        }
        if m.platform || m.alt {
            return false;
        }
        let Some(first) = grid.at(0, 0) else {
            return false;
        };
        let last = (grid.rows.len() - 1, grid.cols.len() - 1);
        if key == "a" && m.control && !m.shift {
            self.grid.anchor = Some(first);
            self.grid.focus = grid.at(last.0, last.1);
            self.copied = false;
            cx.notify();
            return true;
        }
        if m.control {
            return false;
        }
        if key == "enter" && self.grid.focus.is_none() {
            self.pick_cell(first, false, false, cx);
            return true;
        }
        let Some((r, c)) = self.grid.focus.and_then(|cell| grid.index(cell)) else {
            return false;
        };
        if !m.shift {
            let next = match key {
                "down" | "enter" if r == last.0 && grid.end < grid.total => {
                    Some(Read::Rows(grid.end, Target::First(grid.cols[c])))
                }
                "up" if r == 0 && grid.start > 0 => Some(Read::Rows(
                    grid.start.saturating_sub(BLOCK),
                    Target::Last(grid.cols[c]),
                )),
                _ => None,
            };
            if let Some(action) = next {
                if self.grid.job.is_none() {
                    self.query_sheet(action, cx);
                }
                return true;
            }
        }
        let (y, x) = match key {
            "escape" => {
                self.grid.focus = None;
                self.grid.anchor = None;
                self.copied = false;
                cx.notify();
                return true;
            }
            "up" => (r.saturating_sub(1), c),
            "down" | "enter" => ((r + 1).min(last.0), c),
            "left" => (r, c.saturating_sub(1)),
            "right" => (r, (c + 1).min(last.1)),
            "home" => (r, 0),
            "end" => (r, last.1),
            _ => return false,
        };
        if let Some(cell) = grid.at(y, x) {
            self.pick_cell(cell, m.shift, false, cx);
        }
        true
    }

    fn grid_strip(&self, p: Palette, cx: &Context<Self>) -> Div {
        let g = self.page.grid.as_ref().unwrap();
        let navigate = |next: bool| {
            let (id, icon, name, key, ok) = if next {
                (
                    "more-rows",
                    "\u{e70d}",
                    t("下一组行", "Next rows"),
                    "Alt+PageDown",
                    g.end < g.total,
                )
            } else {
                (
                    "earlier-rows",
                    "\u{e70e}",
                    t("上一组行", "Previous rows"),
                    "Alt+PageUp",
                    g.start > 0,
                )
            };
            let enabled = ok && self.grid.requested.is_none();
            command_icon(id, icon, p, enabled, false)
                .role(Role::Button)
                .aria_label(name)
                .tooltip(hint_in(Scope::Preview, name, key))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |s, _, _, cx| s.move_block(next, cx)))
                })
        };
        let address = if let Some(field) = &self.jump.input {
            div()
                .w(px(102.))
                .child(crate::native_picker::view::field(Input::new(field), p))
                .into_any_element()
        } else {
            let label = match self.grid.range() {
                Some((a, b)) if a != b => format!("{}:{}", a.label(), b.label()),
                Some((_, b)) => b.label(),
                None => t("定位单元格", "Go to cell").to_owned(),
            };
            div()
                .id("sheet-address")
                .flex_none()
                .h(px(26.))
                .flex()
                .items_center()
                .min_w(px(78.))
                .px_2()
                .border_1()
                .border_color(p.edge)
                .rounded_md()
                .bg(p.field)
                .text_color(p.ink)
                .role(Role::Button)
                .aria_label(t("定位单元格", "Go to cell"))
                .cursor_pointer()
                .hover(move |s| s.bg(p.over))
                .active(move |s| s.bg(p.selected))
                .child(label)
                .tooltip(hint_in(
                    Scope::Preview,
                    t("输入单元格地址，如 D6", "Enter a cell address, such as D6"),
                    "Ctrl+G",
                ))
                .on_click(cx.listener(|s, _, w, cx| s.start_jump(w, cx)))
                .into_any_element()
        };
        let value = self
            .grid
            .focus
            .and_then(|a| {
                if let Some(formula) = g.styles.get(&a).and_then(|f| f.formula.as_ref()) {
                    return Some(format!("={formula}"));
                }
                g.cell_text(&self.page.lines, a).map(str::to_owned)
            })
            .unwrap_or_default();
        let hint = if self.grid.job.is_some() {
            if self.grid.requested.is_some() {
                t("加载中…", "Loading…")
            } else {
                t("查找中…", "Searching…")
            }
        } else if let Some(note) = self.grid.note.as_deref() {
            note
        } else if self.grid.incomplete {
            t(
                "最多显示 500 个匹配单元格。",
                "Showing up to 500 matching cells.",
            )
        } else {
            &value
        };
        let range = if g.total > BLOCK {
            format!("{}–{} / {}", g.start + 1, g.end, g.total)
        } else {
            String::new()
        };
        div()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .flex_none()
            .gap_2()
            .px_3()
            .h(px(38.))
            .bg(p.chrome)
            .text_color(p.dim)
            .text_size(px(12.))
            .border_b_1()
            .border_color(p.divider)
            .child(address)
            .child(
                div()
                    .id("active-cell-value")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(if self.grid.note.is_some() {
                        p.warning
                    } else {
                        p.ink
                    })
                    .child(hint.to_owned())
                    .tooltip(crate::native_picker::view::hint(limit(hint, 512), "")),
            )
            .when(g.total > BLOCK, |d| d.child(navigate(false)))
            .when(!range.is_empty(), |d| {
                d.child(div().flex_none().child(range))
            })
            .when(g.total > BLOCK, |d| d.child(navigate(true)))
    }
    pub(in super::super) fn grid_view(&self, p: Palette, cx: &Context<Self>) -> Div {
        let g = self.page.grid.as_ref().unwrap();
        let reader = self.full.as_ref().unwrap();
        let mut body = div()
            .flex_1()
            .w_full()
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(p.bg)
            .child(self.grid_strip(p, cx));
        if g.rows.is_empty() || g.cols.is_empty() {
            return body.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.dim)
                    .child(t("没有可见单元格", "No visible cells")),
            );
        }
        let (x, viewport) = {
            let state = reader.lines.0.borrow();
            let base = &state.base_handle;
            (
                -f32::from(base.offset().x),
                f32::from(base.bounds().size.width),
            )
        };
        let cols = visible_columns(
            x,
            if viewport < 1. { 1500. } else { viewport },
            g.cols.len(),
        );
        let offset = cols.start as f32 * COL;
        let head = div()
            .flex()
            .h(px(ROW))
            .flex_none()
            .overflow_hidden()
            .relative()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.edge)
            .text_size(px(12.))
            .text_color(p.dim)
            .child(
                div()
                    .absolute()
                    .left(px(GUTTER + offset - x))
                    .top_0()
                    .flex()
                    .children(cols.clone().map(|col| {
                        let n = g.cols[col];
                        let selected = self.grid.focus.is_some_and(|target| target.col == n);
                        div()
                            .flex_none()
                            .w(px(COL))
                            .h(px(ROW))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_r_1()
                            .border_color(p.divider)
                            .when(selected, |d| {
                                d.bg(p.soft)
                                    .text_color(p.active)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .child(column_name(n))
                    })),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(GUTTER))
                    .h_full()
                    .bg(p.chrome)
                    .border_r_1()
                    .border_color(p.edge),
            );
        body = body.child(head);
        let list = uniform_list(
            "grid-rows",
            g.rows.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let Some(g) = &s.page.grid else {
                    return Vec::new();
                };
                range
                    .filter_map(|i| {
                        let &id = g.rows.get(i)?;
                        let Line::Cells(fields) = s.page.lines.get(i)? else {
                            return None;
                        };
                        let selected = s.grid.range();
                        let width = GUTTER + COL * g.cols.len() as f32;
                        let mut row = div()
                            .flex()
                            .flex_none()
                            .relative()
                            .h(px(ROW))
                            .w(px(width))
                            .border_b_1()
                            .border_color(p.divider)
                            .text_size(px(13.))
                            .text_color(p.ink)
                            .child(div().w(px(GUTTER + offset)).flex_none());
                        for j in cols.clone() {
                            let cell = Cell {
                                row: id,
                                col: g.cols[j],
                            };
                            let active = s.grid.focus == Some(cell);
                            let chosen = selected.is_some_and(|(a, b)| cell.inside(a, b));
                            let style = g.styles.get(&cell);
                            let text = &fields[j];
                            let hit = s
                                .grid
                                .hits
                                .binary_search_by_key(&(id, cell.col), |a| (a.row, a.col))
                                .is_ok();
                            let mut field = div()
                                .id(("sheet-cell", i * WIDTH + j))
                                .flex_none()
                                .w(px(COL))
                                .h_full()
                                .flex()
                                .items_center()
                                .border_r_1()
                                .border_color(p.divider)
                                .px_2()
                                .role(Role::GridCell)
                                .aria_selected(chosen)
                                .aria_label(format!("{} {}", cell.label(), limit(text, 96)))
                                .when(!chosen, |d| d.hover(move |d| d.bg(p.over)))
                                .when(hit && !chosen, |d| d.bg(p.soft).text_color(p.active))
                                .when(chosen, |d| d.bg(p.selected))
                                .when(active, |d| d.border_1().border_color(p.active))
                                .when(style.is_some_and(|f| f.bold), |d| {
                                    d.font_weight(FontWeight::SEMIBOLD)
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .when(style.is_some_and(|f| f.number), |d| d.text_right())
                                        .child(text.clone()),
                                )
                                .on_click(cx.listener(move |s, ev: &ClickEvent, w, cx| {
                                    if let Some(handle) =
                                        s.full.as_ref().and_then(|r| r.restore.clone())
                                    {
                                        handle.focus(w, cx);
                                    }
                                    s.grid.reset_job();
                                    s.pick_cell(cell, ev.modifiers().shift, false, cx)
                                }));
                            if text.chars().take(13).count() >= 12 {
                                let v = limit(text, 512);
                                field = field
                                    .tooltip(move |w, cx| Tooltip::new(v.clone()).build(w, cx));
                            }
                            row = row.child(field);
                        }
                        let current = s.grid.focus.is_some_and(|c| c.row == id);
                        Some(
                            row.child(
                                div()
                                    .absolute()
                                    .left(px(x))
                                    .top_0()
                                    .h_full()
                                    .w(px(GUTTER))
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .pr_2()
                                    .border_r_1()
                                    .border_color(p.edge)
                                    .bg(if current { p.soft } else { p.chrome })
                                    .text_size(px(12.))
                                    .text_color(if current { p.active } else { p.dim })
                                    .when(current, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child((id + 1).to_string()),
                            ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&reader.lines)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(Some(0))
        .size_full();
        body.child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .relative()
                .child(list)
                .child(Scrollbar::vertical(&reader.lines).viewport_from_layout())
                .child(Scrollbar::horizontal(&reader.lines).viewport_from_layout()),
        )
    }
}
