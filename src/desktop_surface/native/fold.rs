//! Auto folding changes only the visible surface. The stored rectangle,
// scroll offset and tab continue to describe the expanded widget.
use super::*;
const ENTER: Duration = Duration::from_millis(130);
const LEAVE: Duration = Duration::from_millis(460);

#[derive(Default)]
pub(super) struct Reveal {
    open: bool,
    deadline: Option<Instant>,
    keyboard: bool,
    just_folded: bool,
}
impl Reveal {
    fn update(&mut self, now: Instant, inside: bool, held: bool) -> bool {
        if self.open == inside || held {
            self.deadline = None;
            return false;
        }
        let when = self
            .deadline
            .get_or_insert(now + if inside { ENTER } else { LEAVE });
        if *when > now {
            return false;
        }
        self.open = inside;
        self.deadline = None;
        true
    }
}

impl Scene {
    pub(super) fn folded(&self, win: &str) -> bool {
        self.visit.is_none()
            && self.spec(win)["autoFold"] == true
            && !self.views.get(win).is_some_and(|v| v.reveal.open)
    }
    pub(super) fn full_bounds(&self, id: &str) -> Option<Rect> {
        let spec = self.spec(id);
        if spec.is_null() {
            return None;
        }
        Some(self.screens.get(self.spec_screen(spec))?.panel(spec))
    }
    pub(super) fn toggle_fold(&mut self, id: &str) {
        let auto = self.spec(id)["autoFold"] != true;
        let Some(spec) = self.spec_mut(id) else {
            return;
        };
        spec["autoFold"] = auto.into();
        let view = self.views.entry(id.into()).or_default();
        // A click should collapse now, not re-open under the stationary
        // pointer. Re-arm on exit or the next move across the title bar.
        view.reveal = Reveal {
            open: !auto,
            just_folded: auto,
            ..Default::default()
        };
        if auto {
            self.reset_folders();
            if self.focus.as_ref().is_some_and(|h| h.window() == id) {
                self.selected.clear();
                self.anchor = None;
                self.focus = Some(Hit::Header(id.into()));
            }
        }
        self.invalidate(id);
        self.save();
    }
    pub(super) fn reveal_for_key(&mut self, id: &str) {
        if id.is_empty() || self.spec(id)["autoFold"] != true {
            return;
        }
        let v = self.views.entry(id.into()).or_default();
        v.reveal.keyboard = true;
        v.reveal.just_folded = false;
        v.reveal.deadline = None;
        if !v.reveal.open {
            v.reveal.open = true;
            self.invalidate(id);
        }
    }
    pub(super) fn release_keyboard(&mut self) {
        for v in self.views.values_mut() {
            v.reveal.keyboard = false
        }
    }
    pub(super) fn rearm_fold(&mut self) {
        for v in self.views.values_mut() {
            v.reveal.just_folded = false
        }
    }
    pub(super) fn fold_deadline(&self) -> Option<Instant> {
        self.views.values().filter_map(|v| v.reveal.deadline).min()
    }
    pub(super) fn tick_fold(&mut self, now: Instant) {
        if self.visit.is_some() {
            return;
        }
        let hit = if self.foreign || self.dragging {
            self.drop.as_ref()
        } else {
            self.hover.as_ref()
        };
        let pointer = hit.map_or("", Hit::window);
        let pressed = self
            .pressed
            .as_ref()
            .and_then(|p| p.hit.as_ref())
            .map_or("", Hit::window);
        let hidden = self.hidden();
        for spec in array(&self.data["layout"]["windows"]) {
            let id = strval(spec, "id");
            let Some(view) = self.views.get_mut(id) else {
                continue;
            };
            if hidden || spec["autoFold"] != true {
                view.reveal = Reveal::default();
                continue;
            }
            if pointer != id {
                view.reveal.just_folded = false
            }
            let hold = view.reveal.just_folded
                || pressed == id
                || self.moving.as_ref().is_some_and(|m| m.0 == id)
                || (view.reveal.keyboard && self.focus.as_ref().is_some_and(|h| h.window() == id))
                || (self.preview && self.focus.as_ref().is_some_and(|h| h.window() == id));
            if view.reveal.update(now, pointer == id, hold) {
                view.art = None;
                self.redraw = true;
                if !view.reveal.open
                    && self.focus.as_ref().is_some_and(|h| h.window() == id)
                    && !self.dragging
                    && !self.foreign
                {
                    // A hidden selection must not consume Delete or F2.
                    self.selected.clear();
                    self.anchor = None;
                    self.focus = Some(Hit::Header(id.into()));
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_pass_through_does_not_open_and_gaps_do_not_flicker() {
        let mut r = Reveal::default();
        let t = Instant::now();
        assert!(!r.update(t, true, false));
        assert!(!r.update(t + ENTER / 2, false, false));
        assert!(!r.open && r.deadline.is_none());
        r.update(t + ENTER, true, false);
        assert!(r.update(t + ENTER * 2, true, false));
        r.update(t + LEAVE, false, false);
        assert!(!r.update(t + LEAVE + ENTER, true, false));
        assert!(r.open);
        r.update(t + LEAVE * 2, false, false);
        assert!(!r.update(t + LEAVE * 3, false, true));
        assert!(r.open && r.deadline.is_none());
        r.update(t + LEAVE * 4, false, false);
        assert!(r.update(t + LEAVE * 5, false, false));
        assert!(!r.open)
    }
}
