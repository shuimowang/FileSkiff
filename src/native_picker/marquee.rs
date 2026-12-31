//! Rubber-band selection. Pointer coordinates live in list content space so
//! auto-scrolling can extend a selection past the visible virtual rows.
use super::{Browser, PaneEvent, view::Palette};
use gpui::{prelude::*, *};
use std::{collections::BTreeSet, time::Duration};

#[derive(Clone, Copy)]
struct Grid {
    width: f32,
    cols: usize,
    height: f32,
    tiles: bool,
}
impl Grid {
    fn cell_width(self) -> f32 {
        (self.width - 8.).max(1.) / self.cols as f32
    }
    fn at(self, x: f32, y: f32) -> Option<usize> {
        if x < 0. || y < 0. || x >= self.width {
            return None;
        }
        let row = (y / self.height).floor() as usize;
        if !self.tiles {
            return Some(row);
        }
        let col = ((x - 4.) / self.cell_width()).floor().max(0.) as usize;
        (col < self.cols).then_some(row * self.cols + col)
    }
    fn hits(self, from: (f32, f32), to: (f32, f32), count: usize) -> Vec<usize> {
        let y0 = from.1.min(to.1).max(0.);
        let y1 = from.1.max(to.1).max(0.);
        let x0 = from.0.min(to.0);
        let x1 = from.0.max(to.0);
        let first = (y0 / self.height).floor() as usize;
        let last = (y1 / self.height).floor() as usize;
        let mut hits = vec![];
        for row in first..=last.min(count / self.cols) {
            if self.tiles
                && (y0 >= (row + 1) as f32 * self.height - 4. || y1 < row as f32 * self.height + 4.)
            {
                continue;
            }
            for col in 0..self.cols {
                let pos = row * self.cols + col;
                if pos >= count {
                    break;
                }
                if !self.tiles
                    || (x0 < 4. + (col + 1) as f32 * self.cell_width() - 3.
                        && x1 >= 7. + col as f32 * self.cell_width())
                {
                    hits.push(pos);
                }
            }
        }
        hits
    }
}

pub(super) struct Band {
    start: (f32, f32),
    point: Point<Pixels>,
    original: BTreeSet<usize>,
    old_cursor: Option<usize>,
    old_anchor: Option<usize>,
    old_focus: Option<usize>,
    columns: usize,
    modifiers: Modifiers,
    clicked: Option<usize>,
    double: bool,
    dragging: bool,
    generation: u64,
    _ticker: Option<Task<()>>,
}
impl Browser {
    fn geometry(&self) -> (Bounds<Pixels>, f32, Grid) {
        let scroll = self.scroll.0.borrow();
        let bounds = scroll.base_handle.bounds();
        let offset = f32::from(scroll.base_handle.offset().y);
        let height = self.measured_rows().height;
        (
            bounds,
            offset,
            Grid {
                width: f32::from(bounds.size.width),
                cols: self.columns(),
                height,
                tiles: self.tile_edge > 0,
            },
        )
    }
    pub(super) fn cancel_marquee(&mut self, restore: bool) {
        if let Some(band) = self.marquee.take()
            && restore
            && band.generation == self.generation
        {
            self.published_selection.changed();
            self.selected = band.original;
            self.cursor = band.old_cursor;
            self.anchor = band.old_anchor;
            self.focus_only = band.old_focus;
        }
    }
    pub(super) fn marquee_begin(
        &mut self,
        ev: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.button != MouseButton::Left
            || self.busy
            || self.shown.is_empty()
            || self.ops.active()
            || self.creating
            || self.ops.modal()
            || self.archives.modal()
            || self.bulk.modal()
            || cx.has_active_drag()
        {
            return;
        }
        // A new press must not inherit a half-made selection after capture loss.
        self.cancel_marquee(true);
        let (bounds, off, grid) = self.geometry();
        let pt = ev.position;
        if !bounds.contains(&pt) || pt.x > bounds.right() - px(11.) {
            return;
        }
        let x = f32::from(pt.x - bounds.left());
        let y = f32::from(pt.y - bounds.top()) - off;
        let clicked = grid.at(x, y).filter(|i| *i < self.shown.len());
        if let Some(i) = clicked {
            let idx = self.shown[i];
            let row = &self.rows[idx];
            // Dragging an already-selected item, its name or icon transfers
            // files. The remaining row and cell space can start a marquee.
            let on_item = if grid.tiles {
                let dx = x - 4. - (i % grid.cols) as f32 * grid.cell_width();
                let dy = y % grid.height;
                dx >= 7. && dx < grid.cell_width() - 7. && dy >= 5. && dy < grid.height - 5.
            } else {
                let label: SharedString = row.name.clone().into();
                let run = w.text_style().to_run(label.len());
                let font = if self.session.mode == super::Mode::Browse {
                    14.
                } else {
                    super::appearance::PICKER_TEXT
                };
                let width = f32::from(
                    w.text_system()
                        .shape_line(label, px(font), &[run], None)
                        .width,
                );
                let text_area = self.detail_name_width(grid.width);
                let padding = if self.session.mode == super::Mode::File {
                    // Outer and inner row padding, thumbnail slot, gap and
                    // a little tolerance at the end of the rendered name.
                    16. + super::appearance::PICKER_THUMB + 8. + 8.
                } else {
                    64.
                };
                x >= 9. && x < (width + padding).min(text_area)
            };
            if on_item || self.selected.contains(&idx) {
                return;
            }
        }
        cx.stop_propagation();
        cx.emit(PaneEvent::Activate);
        self.focus.focus(w, cx);
        self.user_selection(cx);
        self.marquee = Some(Band {
            start: (x, y),
            point: pt,
            original: self.selected.clone(),
            old_cursor: self.cursor,
            old_anchor: self.anchor,
            old_focus: self.focus_only,
            columns: grid.cols,
            modifiers: ev.modifiers,
            clicked,
            double: ev.click_count >= 2,
            dragging: false,
            generation: self.generation,
            _ticker: None,
        });
        cx.notify();
    }

    fn update_marquee(&mut self, pt: Point<Pixels>, auto: bool, cx: &mut Context<Self>) {
        let (bounds, mut off, grid) = self.geometry();
        let files_only = self.multiple_files();
        let Some(band) = self.marquee.as_mut() else {
            return;
        };
        if self.generation != band.generation || !self.visible || band.columns != grid.cols {
            self.cancel_marquee(true);
            cx.notify();
            return;
        }
        band.point = pt;
        let x = f32::from(pt.x - bounds.left()).clamp(0., grid.width.max(0.));
        let y = f32::from(pt.y - bounds.top());
        let height = f32::from(bounds.size.height);
        if !band.dragging {
            if (band.start.0 - x).abs().max((band.start.1 - y + off).abs()) < 4. {
                return;
            }
            band.dragging = true;
            band._ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(38))
                        .await;
                    if !this
                        .update(cx, |s, cx| {
                            let Some(current) = s.marquee.as_ref() else {
                                return false;
                            };
                            s.update_marquee(current.point, true, cx);
                            true
                        })
                        .unwrap_or(false)
                    {
                        break;
                    }
                }
            }));
        }
        if auto {
            let delta = if y < 18. {
                (18. - y).min(44.)
            } else if y > height - 18. {
                (height - y - 18.).max(-44.)
            } else {
                return;
            };
            let handle = &self.scroll.0.borrow().base_handle;
            let next = (off + delta).clamp(-f32::from(handle.max_offset().y).max(0.), 0.);
            if next == off {
                return;
            }
            off = next;
            handle.set_offset(point(px(0.), px(off)));
        }
        let end = (x, y.clamp(0., height.max(0.)) - off);
        let mut hits = grid.hits(band.start, end, self.shown.len());
        if files_only {
            hits.retain(|&pos| !self.rows[self.shown[pos]].dir);
        }
        let mut selected = if band.modifiers.control || band.modifiers.shift {
            band.original.clone()
        } else {
            BTreeSet::new()
        };
        if files_only {
            selected.retain(|id| !self.rows[*id].dir);
        }
        for pos in hits.iter().copied() {
            let idx = self.shown[pos];
            if band.modifiers.control && band.original.contains(&idx) {
                selected.remove(&idx);
            } else {
                selected.insert(idx);
            }
        }
        let last = if end.1 < band.start.1 {
            hits.first()
        } else {
            hits.last()
        };
        self.cursor = last
            .copied()
            .filter(|i| selected.contains(&self.shown[*i]))
            .or_else(|| self.shown.iter().position(|idx| selected.contains(idx)));
        self.jump.clear();
        self.focus_only = None;
        self.anchor = hits.first().copied().or(self.cursor);
        if self.selected != selected {
            self.published_selection.changed();
            self.selected = selected;
        }
        cx.notify();
    }

    pub(super) fn marquee_layer(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.shown.is_empty() {
            return None;
        }
        let band = self.marquee.as_ref();
        let (x, y) = band.map_or((0., 0.), |b| b.start);
        let (bounds, off, _) = self.geometry();
        let start = point(bounds.left() + px(x), bounds.top() + px(y + off));
        let weak = cx.weak_entity();
        let end = band.map(|b| b.point).unwrap_or_default();
        let active = band.is_some_and(|b| b.dragging);
        Some(
            canvas(
                |_, _, _| (),
                move |_, _, w, _| {
                    if active {
                        let ax = start.x.clamp(bounds.left(), bounds.right());
                        let ay = start.y.clamp(bounds.top(), bounds.bottom());
                        let bx = end.x.clamp(bounds.left(), bounds.right());
                        let by = end.y.clamp(bounds.top(), bounds.bottom());
                        let rect = Bounds::new(
                            point(ax.min(bx), ay.min(by)),
                            size((ax - bx).abs().max(px(1.)), (ay - by).abs().max(px(1.))),
                        );
                        w.paint_quad(quad(
                            rect,
                            px(2.),
                            p.active.opacity(0.12),
                            px(1.),
                            p.active,
                            BorderStyle::default(),
                        ));
                    }
                    let view = weak.clone();
                    w.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        if !view
                            .read_with(cx, |s, _| s.marquee.is_some())
                            .unwrap_or(false)
                        {
                            return;
                        }
                        let _ = view.update(cx, |s, cx| {
                            if s.marquee.is_none() {
                                return;
                            }
                            cx.stop_propagation();
                            if ev.pressed_button == Some(MouseButton::Left) {
                                s.update_marquee(ev.position, false, cx);
                            } else {
                                // No matching release was observed. Escape and capture loss
                                // should both leave the original files selected.
                                s.cancel_marquee(true);
                                cx.notify();
                            }
                        });
                    });
                    w.on_mouse_event(move |ev: &MouseUpEvent, phase, w, cx| {
                        if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
                            return;
                        }
                        if !weak
                            .read_with(cx, |s, _| s.marquee.is_some())
                            .unwrap_or(false)
                        {
                            return;
                        }
                        let _ = weak.update(cx, |s, cx| {
                            if s.marquee.is_none() {
                                return;
                            }
                            s.update_marquee(ev.position, false, cx);
                            let Some(band) = s.marquee.take() else {
                                return;
                            };
                            cx.stop_propagation();
                            if band.dragging && s.multiple_files() {
                                s.typed = false;
                                s.error.clear();
                                s.sync_picker_name(w, cx);
                            } else if !band.dragging {
                                if let Some(i) = band.clicked {
                                    if band.double {
                                        s.open_item(i, w, cx);
                                    } else {
                                        s.select(
                                            i,
                                            band.modifiers.control,
                                            band.modifiers.shift,
                                            w,
                                            cx,
                                        );
                                    }
                                } else if !band.modifiers.control && !band.modifiers.shift {
                                    s.clear_selection(w, cx);
                                }
                            }
                            cx.notify();
                        });
                    });
                },
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Grid;
    #[test]
    fn clicks_and_drags_at_the_end_of_a_scaled_view_match_the_rendered_cells() {
        // Actual client geometry from the 1,400-item fixture at 125% scaling.
        for (cols, pitch_px, nominal) in [
            (1, 40., 32.),
            (7, 132., 106.),
            (5, 182., 146.),
            (4, 37., 30.),
            (1, 42., 34.),
        ] {
            let count = 1400usize;
            let rows = count.div_ceil(cols);
            let height = pitch_px / 1.25;
            let extent = rows as f32 * height;
            let layout = super::super::row_metrics::RowMetrics::from_size(
                rows,
                extent,
                546.,
                546. - extent,
                nominal,
            );
            let grid = Grid {
                width: 936.,
                cols,
                height: layout.height,
                tiles: nominal != 32.,
            };
            let y = extent - height / 2.;
            assert_eq!(grid.at(7., y), Some(count - cols));
            assert_eq!(
                grid.hits((7., y - 2. * height), (64., y), count),
                [count - 3 * cols, count - 2 * cols, count - cols]
            );
            assert_eq!(
                grid.hits((64., y), (7., y - 2. * height), count),
                [count - 3 * cols, count - 2 * cols, count - cols]
            );
        }
    }
    #[test]
    fn reverse_drag_hits_partial_rows_and_stops_at_last_item() {
        let grid = Grid {
            width: 900.,
            cols: 1,
            height: 36.,
            tiles: false,
        };
        assert_eq!(grid.hits((670., 280.), (100., 44.), 4), vec![1, 2, 3]);
        assert!(grid.hits((20., 150.), (10., 190.), 4).is_empty());
    }
    #[test]
    fn grid_drag_respects_columns_and_incomplete_last_row() {
        let grid = Grid {
            width: 408.,
            cols: 4,
            height: 100.,
            tiles: true,
        };
        assert_eq!(
            grid.hits((271., 258.), (135., 23.), 10),
            vec![1, 2, 5, 6, 9]
        );
        assert_eq!(grid.at(15., 132.), Some(4));
    }
}
