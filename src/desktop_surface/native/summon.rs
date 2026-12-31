//! Temporary access to the existing boards. The Explorer surface stays
//! attached. Only view state is borrowed; no paths or bitmap caches are copied.
use super::*;
use std::rc::Rc;
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::*,
    },
};

#[derive(Clone, Copy)]
pub(super) struct Origin {
    hwnd: isize,
    thread: u32,
    pid: u32,
}
impl Origin {
    pub(super) fn current() -> Self {
        unsafe {
            let h = GetForegroundWindow();
            let mut pid = 0;
            let thread = GetWindowThreadProcessId(h, &mut pid);
            Self {
                hwnd: h as isize,
                thread,
                pid,
            }
        }
    }
    fn valid(&self) -> bool {
        if self.hwnd == 0 || self.thread == 0 || self.pid == 0 {
            return false;
        }
        unsafe {
            let h = self.hwnd as HWND;
            let mut pid = 0;
            GetWindowThreadProcessId(h, &mut pid) == self.thread
                && pid == self.pid
                && IsWindowVisible(h) != 0
                && IsIconic(h) == 0
                && IsWindowEnabled(h) != 0
        }
    }
    fn restore(&self, source: isize) {
        // Never bring a window forward after the user has already switched
        // to another app. Do not send synthetic keys or attach input queues.
        if self.valid() && unsafe { GetForegroundWindow() } as isize == source {
            unsafe {
                SetForegroundWindow(self.hwnd as _);
            }
        }
    }
}

fn screen_at(origin: Origin) -> Option<(Monitor, (i32, i32))> {
    unsafe {
        let mut cursor = POINT::default();
        let positioned = GetCursorPos(&mut cursor) != 0;
        let screen = if positioned {
            MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
        } else {
            MonitorFromWindow(origin.hwnd as _, MONITOR_DEFAULTTONEAREST)
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if screen.is_null() || GetMonitorInfoW(screen, &mut info) == 0 {
            return None;
        }
        let RECT {
            left,
            top,
            right,
            bottom,
        } = info.rcWork;
        if right <= left || bottom <= top {
            return None;
        }
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        let m = Monitor {
            area: Rect {
                x: left,
                y: top,
                w: right - left,
                h: bottom - top,
            },
            scale: (x as f32 / 96.).clamp(0.75, 5.),
        };
        let point = if positioned {
            (cursor.x, cursor.y)
        } else {
            (left + (right - left) / 2, top + (bottom - top) / 2)
        };
        Some((m, point))
    }
}

fn placement(
    m: Monitor,
    point: (i32, i32),
    desired_height: impl FnOnce(i32) -> i32,
) -> (Rect, Monitor, Rect) {
    let a = m.area;
    let w = m.px(1280).min(a.w);
    let h = m.px(840).min(a.h);
    let viewport = Rect {
        x: point.0 - w / 2,
        y: point.1 - h / 2,
        w,
        h,
    }
    .clip(a);
    let local = Monitor {
        area: Rect {
            x: 0,
            y: 0,
            w: viewport.w,
            h: viewport.h,
        },
        scale: m.scale,
    };
    let inset = m.px(12);
    let inner = Rect {
        x: inset,
        y: inset,
        w: (w - 2 * inset).max(1),
        h: (h - 2 * inset).max(1),
    };
    let width = m.px(620).min(inner.w);
    let height = desired_height(width).min(m.px(502)).min(inner.h);
    let panel = Rect {
        x: point.0 - viewport.x - width / 2,
        y: point.1 - viewport.y - m.px(68),
        w: width,
        h: height,
    }
    .clip(inner);
    (viewport, local, panel)
}

struct Saved {
    hwnd: isize,
    screens: Vec<Monitor>,
    hit: Vec<(Rect, Hit)>,
    views: HashMap<String, View>,
    selected: HashSet<String>,
    focus: Option<Hit>,
    anchor: Option<Hit>,
    mouse: (i32, i32),
    notice: Option<(String, Instant)>,
}

pub(super) struct Visit {
    pub(super) canvas: Rc<Canvas>,
    pub(super) board: String,
    pub(super) bounds: Rect,
    point: (i32, i32),
    pub(super) tabs: HashMap<String, String>,
    saved: Saved,
    origin: Origin,
    pub(super) showing: bool,
    dismiss: Option<bool>,
}
impl Visit {
    pub(super) fn hide(&self, restore: bool) {
        if restore {
            self.origin.restore(self.canvas.hwnd());
        }
        self.canvas.hide_popup()
    }
}

impl Scene {
    pub(super) fn empty_visit(&mut self, canvas: &Canvas) -> Result<()> {
        let Some(v) = &self.visit else { return Ok(()) };
        let m = self.screens[0];
        let mut r = v.bounds;
        r.h = r.h.min(m.px(138));
        let mut p = Painter::new(r.w, r.h).ok_or_else(msg_error)?;
        p.round(0, 0, r.w, r.h, m.px(12), 0xff000000 | board::DEEP);
        p.outline(0, 0, r.w, r.h, m.px(12), board::HAIRLINE);
        let pad = m.px(16);
        let h = m.px(36);
        p.text(
            pad,
            pad,
            r.w - pad * 2,
            h,
            m.px(15),
            board::INK,
            t("还没有桌面组件", "No desktop widgets yet"),
            true,
            false,
        );
        p.text(
            pad,
            pad + h,
            r.w - pad * 2,
            h,
            m.px(13),
            board::SUB,
            t(
                "右键桌面选择「添加组件」，或在全盘搜索中固定搜索。",
                "Right-click the desktop and choose Add widget, or pin a search.",
            ),
            false,
            false,
        );
        p.text(
            pad,
            pad + h * 2,
            r.w - pad * 2,
            h,
            m.px(12),
            board::SUB,
            t("按 Esc 收起", "Press Esc to dismiss"),
            false,
            false,
        );
        let x = r.w - h - m.px(6);
        p.symbol(x, m.px(6), h, h, m.px(13), board::INK, "\u{e711}");
        self.hits = vec![(
            Rect {
                x: r.x + x,
                y: r.y + m.px(6),
                w: h,
                h,
            },
            Hit::Tool(String::new(), "close"),
        )];
        self.board_items = 0;
        self.board_resolved = 0;
        self.desk_resolved = 0;
        self.redraw = false;
        canvas.paint_native(vec![Layer::new(r.x, r.y, p.finish(), true)], 0, 0, 0, None)
    }
    fn widget_placement(
        &self,
        id: &str,
        monitor: Monitor,
        point: (i32, i32),
    ) -> (Rect, Monitor, Rect) {
        placement(monitor, point, |width| {
            if id.is_empty() {
                return monitor.px(138);
            }
            if let Some((_, height, _, _)) = widgets::dimensions(self.spec(id)) {
                return monitor.px(height + 38);
            }
            let spec = self.effective_spec(self.spec(id));
            let groups: Vec<_> = array(&spec["ids"])
                .iter()
                .filter_map(Value::as_str)
                .map(|g| self.group(g))
                .collect();
            board::visit_height(&spec, &groups, monitor.scale, width)
        })
    }
    pub(super) fn summon(&mut self, origin: Origin) -> Result<()> {
        if self.visit.is_some() {
            self.dismiss_visit(true);
            return Ok(());
        }
        if self.dragging
            || self.foreign
            || self
                .waiting
                .values()
                .any(|r| matches!(r, Reply::Place(..) | Reply::Text(_)))
            || self.pressed.is_some()
            || files::drag::active()
            || self.native_drag.is_some()
        {
            return Ok(());
        }
        let (m, point) = screen_at(origin).ok_or_else(msg_error)?;
        let preferred = self
            .focus
            .as_ref()
            .map(Hit::window)
            .filter(|w| !w.is_empty())
            .unwrap_or(&self.recent_board);
        let id = self
            .windows()
            .iter()
            .find(|s| s["id"] == preferred)
            .or_else(|| {
                self.windows()
                    .iter()
                    .rev()
                    .find(|s| !crate::weather::is_widget(s) && !widgets::time_card(s))
            })
            .or_else(|| self.windows().last())
            .map(|s| strval(s, "id").to_owned())
            .unwrap_or_default();
        let (outer, monitor, bounds) = self.widget_placement(&id, m, point);
        if bounds.w < m.px(260) || bounds.h < m.px(130) {
            return Err(msg_error());
        }
        let canvas = Rc::new(Canvas::popup(outer.x, outer.y, outer.w, outer.h)?);
        self.cancel_item_tip();
        self.reset_folders();
        self.hover = None;
        self.hint_at = None;
        let saved = Saved {
            hwnd: std::mem::replace(&mut self.hwnd, canvas.hwnd()),
            screens: std::mem::replace(&mut self.screens, vec![monitor]),
            hit: std::mem::take(&mut self.hits),
            views: std::mem::take(&mut self.views),
            selected: std::mem::take(&mut self.selected),
            focus: self.focus.take(),
            anchor: self.anchor.take(),
            mouse: self.mouse,
            notice: self.notice.take(),
        };
        self.mouse = (point.0 - outer.x, point.1 - outer.y);
        self.focus = Some(Hit::Body(id.clone()));
        self.visit = Some(Box::new(Visit {
            canvas,
            board: id,
            bounds,
            point: self.mouse,
            saved,
            tabs: HashMap::new(),
            origin,
            showing: false,
            dismiss: None,
        }));
        self.redraw = true;
        Ok(())
    }
    pub(super) fn dismiss_visit(&mut self, restore: bool) {
        if let Some(p) = &mut self.visit {
            p.dismiss = Some(restore)
        }
    }
    pub(super) fn finish_visit(&mut self) {
        let Some(restore) = self.visit.as_ref().and_then(|p| p.dismiss) else {
            return;
        };
        self.cancel_item_tip();
        self.clear_drag();
        self.reset_folders();
        let Some(p) = self.visit.take() else { return };
        p.hide(restore);
        let Saved {
            hwnd,
            screens,
            hit,
            views,
            selected,
            focus,
            anchor,
            mouse,
            notice,
        } = p.saved;
        self.hwnd = hwnd;
        self.screens = screens;
        self.views = views;
        self.hits = hit;
        self.selected = selected;
        self.focus = focus;
        self.anchor = anchor;
        self.hover = None;
        self.hint_at = None;
        self.mouse = mouse;
        self.notice = notice;
        self.recent_board = p.board;
        let keys: HashSet<_> = array(&self.data["groups"])
            .iter()
            .flat_map(|g| array(&g["items"]))
            .map(|row| strval(row, "id"))
            .collect();
        self.selected
            .retain(|id| id == BIN || keys.contains(id.as_str()));
        self.anchor = self
            .anchor
            .take()
            .filter(|h| h.key() == BIN || keys.contains(h.key()));
        self.focus = self
            .focus
            .take()
            .filter(|h| h.key().is_empty() || h.key() == BIN || keys.contains(h.key()));
        self.reconcile_selection();
        self.invalidate_all();
    }
    pub(super) fn show_visit(&mut self) {
        let Some(p) = &mut self.visit else { return };
        if p.showing {
            return;
        }
        let current = unsafe { GetForegroundWindow() } as isize;
        if (current != 0 && current != p.origin.hwnd && current != self.hwnd)
            || !p.canvas.show_popup()
        {
            p.dismiss = Some(false)
        } else {
            p.showing = true
        }
    }
    pub(super) fn switch_widget(&mut self, next: bool) {
        let Some(visit) = &self.visit else { return };
        let widgets = self.windows();
        if widgets.len() < 2 {
            return;
        }
        let i = widgets
            .iter()
            .position(|s| s["id"] == visit.board)
            .unwrap_or(0);
        let i = (i + if next { 1 } else { widgets.len() - 1 }) % widgets.len();
        let dest = strval(&widgets[i], "id").to_owned();
        let (_, _, bounds) = self.widget_placement(&dest, self.screens[0], visit.point);
        self.reset_folders();
        self.selected.clear();
        self.anchor = None;
        self.focus = Some(Hit::Body(dest.clone()));
        if let Some(p) = &mut self.visit {
            p.board = dest.clone();
            p.bounds = bounds
        }
        self.hover = None;
        self.hint_at = None;
        self.invalidate(&dest);
    }
    pub(super) fn visit_key(&mut self, k: u16, flags: usize) -> bool {
        if self.visit.is_none() {
            return false;
        }
        let ctrl = flags & CTRL != 0;
        if self.dragging || self.pressed.is_some() {
            if k == VK_ESCAPE {
                self.dismiss_visit(true)
            }
            return true;
        }
        if k == VK_ESCAPE {
            if self.cascade.len() > 0 {
                self.reset_folders()
            } else {
                self.dismiss_visit(true)
            }
            return true;
        }
        if ctrl && matches!(k, VK_LEFT | VK_RIGHT) && flags & SHIFT != 0 {
            self.switch_widget(k == VK_RIGHT);
            return true;
        }
        // This overlay is an export source, never a second desktop editor.
        matches!(k, VK_APPS | VK_F2)
            || (k == VK_DELETE
                && !self
                    .visit
                    .as_ref()
                    .and_then(|p| self.views.get(&p.board))
                    .is_some_and(|v| !v.query.is_empty()))
            || (ctrl && matches!(k, VK_X | VK_N | VK_V))
    }
    pub(super) fn visit_input(&mut self, msg: u32, flags: usize, pt: isize, delta: i16) {
        if self.visit.is_none() {
            return;
        }
        match msg {
            WM_CLOSE => self.dismiss_visit(true),
            WM_ACTIVATE => {
                if unsafe { GetForegroundWindow() } as isize != self.hwnd {
                    self.dismiss_visit(false);
                }
            }
            WM_RBUTTONUP | WM_MBUTTONUP => {}
            WM_KEYDOWN if self.visit_key(pt as u16, flags) => {}
            _ => self.input(msg, flags, pt, delta),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_size_uses_the_largest_tab_and_keeps_its_own_work_area() {
        let m = Monitor {
            area: Rect {
                x: -1720,
                y: 24,
                w: 1720,
                h: 980,
            },
            scale: 1.25,
        };
        let small = json!({"items":[1,2,3]});
        let large = json!({"items":vec![true;21]});
        let style = json!({"view":"large"});
        let panel = |g: &[&Value]| {
            placement(m, (-1200, 990), |w| {
                board::visit_height(&style, g, m.scale, w)
            })
            .2
        };
        assert!(panel(&[&small]).h < m.px(240));
        assert!(panel(&[&small, &large]).h > m.px(400));
        assert_eq!(panel(&[&small, &large]), panel(&[&large, &small]));
        assert_eq!(panel(&[]).h, m.px(138));
    }
    #[test]
    fn placement_stays_in_the_work_area_including_negative_coordinates() {
        for scale in [0.75, 1., 1.25, 1.5, 2.] {
            for a in [
                Rect {
                    x: -1920,
                    y: -290,
                    w: 1920,
                    h: 1040,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: 800,
                    h: 560,
                },
            ] {
                for point in [
                    (a.x, a.y),
                    (a.x + a.w / 2, a.y + a.h / 2),
                    (a.x + a.w - 1, a.y + a.h - 1),
                ] {
                    let (window, display, panel) =
                        placement(Monitor { area: a, scale }, point, |_| i32::MAX);
                    assert_eq!(window, window.clip(a));
                    assert_eq!(panel, panel.clip(display.area));
                    assert!(panel.contains(
                        (point.0 - window.x).clamp(panel.x, panel.x + panel.w - 1),
                        panel.y
                    ));
                }
            }
        }
    }
}
