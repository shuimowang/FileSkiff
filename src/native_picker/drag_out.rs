//! Shared GPUI → Windows handoff. The active GPUI payload owns the sole
//! long-lived reference to this gesture. A deferred check or a worker reply
//! from a cancelled drag cannot attach itself to a subsequent press.
use super::*;
use std::{cell::Cell, rc::Rc};

pub(super) trait Source: Sized + 'static {
    type Snapshot;
    fn valid(&self, selection: &Self::Snapshot) -> bool;
    fn paths(&self, selection: &Self::Snapshot) -> Vec<String>;
    fn ticket(&self) -> Option<Value> {
        None
    }
    fn failed(&mut self, message: String, cx: &mut Context<Self>);
    fn begin_ole(&mut self, _selection: &Self::Snapshot) {}
    fn end_ole(&mut self) {}
}

pub(super) struct Gesture<S: Source> {
    pub data: S::Snapshot,
    pending: Cell<bool>,
}
impl<S: Source> Gesture<S> {
    pub fn new(
        data: S::Snapshot,
        source: WeakEntity<S>,
        window: &Window,
        cx: &mut App,
    ) -> Rc<Self> {
        let gesture = Rc::new(Self {
            data,
            pending: Cell::new(false),
        });
        let weak = Rc::downgrade(&gesture);
        // GPUI creates its active drag after on_drag returns. A single
        // threshold-crossing move can already land over another window.
        window.defer(cx, move |w, cx| {
            let Some(gesture) = weak.upgrade() else {
                return;
            };
            let _ = source.update(cx, |s, cx| gesture.check(s, w.mouse_position(), w, cx));
        });
        gesture
    }

    pub fn check(
        self: &Rc<Self>,
        s: &S,
        position: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<S>,
    ) {
        if self.pending.get() || !cx.has_active_drag() || files::drag::active() {
            return;
        }
        let Some(hwnd) = placement::hwnd(w) else {
            return;
        };
        if !files::drag::held(hwnd) || !outside(hwnd, position, w) || !s.valid(&self.data) {
            return;
        }
        self.pending.set(true);
        let paths = s.paths(&self.data);
        let ticket = s.ticket();
        let weak = Rc::downgrade(self);
        let prepare = cx.background_spawn(async move {
            match ticket {
                Some(ticket) => files::drag::prepare(&json!({"paths":paths,"shelf":ticket})),
                None => files::drag::desktop(&paths),
            }
        });
        cx.spawn_in(w, async move |this, cx| {
            let payload = prepare.await;
            let Some(gesture) = weak.upgrade() else {
                return;
            };
            let ready = this.update_in(cx, |s, w, cx| {
                gesture.pending.set(false);
                if !cx.has_active_drag()
                    || placement::hwnd(w) != Some(hwnd)
                    || !files::drag::held(hwnd)
                    || !outside(hwnd, w.mouse_position(), w)
                {
                    return None;
                }
                let valid = s.valid(&gesture.data);
                if !cx.stop_active_drag(w) || !valid {
                    return None;
                }
                match payload {
                    Err(e) => {
                        s.failed(e, cx);
                        None
                    }
                    Ok(payload) => {
                        s.begin_ole(&gesture.data);
                        Some(payload)
                    }
                }
            });
            let Ok(Some(prepared)) = ready else { return };
            // GPUI initialized OLE on the UI STA. This future runs as a
            // foreground task, after dispatch, with no window/app borrow
            // across the native modal loop. No worker join or timer.
            let result = prepared.start(hwnd);
            let _ = this.update(cx, |s, cx| {
                s.end_ole();
                if let Err(e) = result {
                    s.failed(e, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn outside(hwnd: isize, pos: Point<Pixels>, w: &Window) -> bool {
    let client = Bounds::new(Point::default(), w.viewport_size());
    files::drag::outside(hwnd, !client.contains(&pos))
}

pub(super) fn can_drop_here(w: &Window) -> bool {
    let p = w.mouse_position();
    let scale = w.scale_factor();
    placement::hwnd(w).is_some_and(|h| {
        files::drag::drop_here(
            h,
            (f32::from(p.x) * scale).round() as i32,
            (f32::from(p.y) * scale).round() as i32,
        )
    })
}

// A lost capture can suppress the previous MouseUp. Never carry its
// selection or pending validation into a later press.
pub(super) fn reset_stale_press(e: &MouseDownEvent, w: &mut Window, cx: &mut App) {
    if e.button == MouseButton::Left && cx.has_active_drag() {
        cx.stop_active_drag(w);
    }
}

pub(super) fn self_drop(w: &Window) -> bool {
    placement::hwnd(w).is_some_and(files::drag::is_source)
}
