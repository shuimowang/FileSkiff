//! Keyboard and pointer navigation shared with the native picker.
//! This module only walks the displayed order. No filesystem reads on keypress.
use super::*;
use std::time::Instant;

const VIEWS: [usize; 5] = [0, 20, 16, 56, 96];
const TYPE_TIMEOUT: Duration = Duration::from_secs(1);

fn next_view(edge: usize, larger: bool) -> usize {
    let i = VIEWS.iter().position(|&v| v == edge).unwrap_or(0);
    VIEWS[if larger {
        (i + 1).min(VIEWS.len() - 1)
    } else {
        i.saturating_sub(1)
    }]
}

#[derive(Default)]
pub(super) struct TypeJump {
    prefix: String,
    last: Option<Instant>,
}
impl TypeJump {
    pub(super) fn clear(&mut self) {
        self.prefix.clear();
        self.last = None;
    }

    fn find<'a>(
        &mut self,
        ch: char,
        now: Instant,
        len: usize,
        cursor: Option<usize>,
        get: impl Fn(usize) -> &'a str,
    ) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let key = ch.to_lowercase().collect::<String>();
        let fresh = self
            .last
            .is_none_or(|t| now.saturating_duration_since(t) >= TYPE_TIMEOUT);
        let cycling = fresh || self.prefix == key;
        if cycling || self.prefix.len() >= 255 {
            self.prefix.clear();
        }
        self.prefix.push_str(&key);
        self.last = Some(now);
        // First letter and repeated letters start after the cursor. More
        // letters refine the current result before trying other rows.
        let start = cursor.map_or(0, |i| i + usize::from(cycling));
        let hit = (0..len).map(|n| (start + n) % len).find(|&i| {
            let mut name = get(i).chars().flat_map(char::to_lowercase);
            self.prefix.chars().all(|c| name.next() == Some(c))
        });
        if hit.is_none() {
            self.clear();
        }
        hit
    }
}

impl Browser {
    pub(super) fn requested_height(&self) -> f32 {
        match self.tile_edge {
            0 => self.detail_row_height(),
            16 | 20 => self.tile_edge as f32 + 14.,
            n => n as f32 + 50.,
        }
    }

    pub(super) fn measured_rows(&self) -> super::row_metrics::RowMetrics {
        let rows = self.shown.len().div_ceil(self.columns());
        super::row_metrics::RowMetrics::measure(&self.scroll, rows, self.requested_height())
    }

    pub(super) fn view_anchor(&self) -> usize {
        let scroll = self.scroll.0.borrow();
        let scroll = &scroll.base_handle;
        let top = -f32::from(scroll.offset().y);
        let bottom = top + f32::from(scroll.bounds().size.height);
        let cols = self.columns();
        let measured = self.measured_rows();
        let height = measured.height;
        self.focus_only
            .or(self.cursor)
            .filter(|pos| {
                let y = (pos / cols) as f32 * height;
                y < bottom && y + height > top
            })
            .unwrap_or_else(|| (measured.first * cols).min(self.shown.len().saturating_sub(1)))
    }

    pub(super) fn visible_cursor(&self) -> Option<usize> {
        self.focus_only
            .or(self.cursor)
            .filter(|i| *i < self.shown.len() && self.view_anchor() == *i)
    }

    /// Run before the uniform list consumes its deferred scroll. A pane
    /// header, toolbar or split may resize it even if the window did not.
    pub(super) fn resize_anchor(&self) -> Option<AnyElement> {
        let pos = self.visible_cursor()?;
        let row = pos / self.columns();
        let handle = self.scroll.clone();
        let old = handle.0.borrow().base_handle.bounds().size.height;
        Some(
            canvas(
                move |bounds, _, _| {
                    if old > bounds.size.height
                        && bounds.size.height > px(0.)
                        && handle.0.borrow().deferred_scroll_to_item.is_none()
                    {
                        handle.scroll_to_item(row, ScrollStrategy::Nearest);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
            .into_any_element(),
        )
    }

    pub(super) fn view_wheel(&self, cx: &Context<Self>) -> AnyElement {
        let weak = cx.weak_entity();
        // Intercept modified wheel input before the virtual list scrolls.
        // An ordinary hitbox also lets overlays occlude this handler.
        canvas(
            |bounds, w, _| w.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hit, w, _| {
                w.on_mouse_event(move |ev: &ScrollEvent, phase, w, cx| {
                    if phase != DispatchPhase::Capture
                        || !ev.modifiers.control
                        || ev.modifiers.alt
                        || !hit.should_handle_scroll(w)
                        || cx.has_active_drag()
                    {
                        return;
                    }
                    let dy = ev.delta.pixel_delta(px(20.)).y;
                    if dy == px(0.) {
                        return;
                    }
                    let _ = weak.update(cx, |s, cx| {
                        if !s.ops.modal()
                            && !s.creating
                            && s.history_menu.is_none()
                            && s.marquee.is_none()
                        {
                            s.change_view(next_view(s.tile_edge, dy > px(0.)), cx);
                        }
                    });
                    cx.stop_propagation();
                    w.prevent_default();
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    pub(super) fn clear_folder_filter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |f, cx| f.set_value("", w, cx));
        self.unfilter_preserving_selection(w, cx);
        self.focus.focus(w, cx);
    }
    pub(super) fn unfilter_preserving_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.user_selection(cx);
        // Programmatic set_value is silent. Rebuild the visible list and keep
        // the same row identities even when the old filter returned one hit.
        self.published_selection.changed();
        let selected = std::mem::take(&mut self.selected);
        self.keep_row_positions(|s| s.refilter(w, cx));
        if !self.busy {
            self.selected = selected;
            if let Some(pos) = self.focus_only.or(self.cursor) {
                self.scroll
                    .scroll_to_item_strict(pos / self.columns(), ScrollStrategy::Nearest);
            }
        }
        cx.notify();
    }

    pub(super) fn locate_new_tab(&self, cx: &mut Context<Self>) {
        if let Some(row) = self.at()
            && Path::new(&row.path).parent().is_some()
        {
            cx.emit(PaneEvent::LocateTab(row.path.clone()));
        }
    }

    // Ctrl+arrows move only the focus rectangle. The active selection is
    // still what Copy, Delete, Preview and external queries should see.
    pub(super) fn list_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &e.keystroke;
        let m = k.modifiers;
        if self.shown.is_empty() || self.source == "bin" || m.platform || m.alt || m.function {
            return false;
        }
        let end = self.shown.len() - 1;
        let focus = self.focus_only.or(self.cursor).filter(|n| *n <= end);
        if focus.is_none()
            && !m.control
            && !m.shift
            && matches!(k.key.as_str(), "up" | "down")
            && let Some(n) = self.neighbours.take()
            && let Some(position) = n.find(k.key == "up", &self.shown, &self.rows)
        {
            self.select(position, false, false, w, cx);
            return true;
        }
        let i = focus.unwrap_or(0);
        let cols = self.columns();
        let page = || self.measured_rows().step * cols;
        let multiple = self.session.mode == Mode::Browse || self.session.config["multiple"] == true;
        let at = match k.key.as_str() {
            "up" => i.saturating_sub(cols),
            "down" => focus.map_or(0, |n| n + cols).min(end),
            "left" if self.tile_edge != 0 => i.saturating_sub(1),
            "right" if self.tile_edge != 0 => focus.map_or(0, |n| n + 1).min(end),
            "home" => 0,
            "end" => end,
            "pageup" => i.saturating_sub(page()),
            "pagedown" => (i + page()).min(end),
            "space" if m.control && multiple => {
                if !e.is_held {
                    self.select(i, true, false, w, cx);
                    self.focus_only = Some(i);
                }
                return true;
            }
            "space" if m.shift && multiple => {
                self.select(i, false, true, w, cx);
                return true;
            }
            _ if !m.control && self.focus.is_focused(w) && !e.prefer_character_input => {
                let text = k.key_char.as_deref().unwrap_or(k.key.as_str());
                let mut chars = text.chars();
                let Some(ch) = chars.next() else { return false };
                if chars.next().is_some() || ch.is_whitespace() || ch.is_control() {
                    return false;
                }
                let mut jump = std::mem::take(&mut self.jump);
                if let Some(pos) = jump.find(ch, Instant::now(), end + 1, focus, |pos| {
                    &self.rows[self.shown[pos]].name
                }) {
                    self.select(pos, false, false, w, cx);
                }
                self.jump = jump;
                return true;
            }
            _ => return false,
        };
        if multiple && m.control && !m.shift {
            self.user_selection(cx);
            self.jump.clear();
            self.focus_only = Some(at);
            self.scroll
                .scroll_to_item(at / cols, ScrollStrategy::Nearest);
            cx.notify();
        } else {
            if m.shift && self.anchor.is_none() {
                self.anchor = Some(i);
            }
            self.select(at, m.control && m.shift, m.shift, w, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{TypeJump, VIEWS, next_view};
    use std::time::{Duration, Instant};
    #[test]
    fn explorer_prefix_cycle_wrap_and_timeout() {
        let files = ["Alpha", "Amber", "Atlas", "Bravo", "Éclair", "文件"];
        let mut jump = TypeJump::default();
        let now = Instant::now();
        let mut hit = |ch, i, ms| {
            jump.find(ch, now + Duration::from_millis(ms), files.len(), i, |p| {
                files[p]
            })
        };
        assert_eq!(hit('a', None, 0), Some(0));
        assert_eq!(hit('M', Some(0), 80), Some(1));
        assert_eq!(hit('a', Some(1), 1500), Some(2));
        assert_eq!(hit('a', Some(2), 1540), Some(0));
        assert_eq!(hit('a', Some(0), 1580), Some(1));
        assert_eq!(hit('é', Some(1), 3000), Some(4));
        assert_eq!(hit('文', Some(4), 5000), Some(5));
        assert_eq!(hit('x', Some(5), 5050), None);
        assert_eq!(hit('b', Some(5), 5110), Some(3));
    }

    #[test]
    fn wheel_keeps_order_and_stops_at_ends() {
        assert_eq!(next_view(0, false), 0);
        assert_eq!(next_view(96, true), 96);
        for pair in VIEWS.windows(2) {
            assert_eq!(next_view(pair[0], true), pair[1]);
            assert_eq!(next_view(pair[1], false), pair[0]);
        }
    }
}
