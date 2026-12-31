//! Spring-loaded folders. Popups are extra layers of the desktop canvas;
//! they never change the active tab, persisted directory or window focus.
mod paint;
use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

const DWELL: Duration = Duration::from_millis(420);
const CROSS: Duration = Duration::from_millis(290);
const MAX_DEPTH: usize = 8;
const ROWS: usize = 11;

struct Level {
    anchor: Hit,
    origin: Rect,
    token: u64,
    root: String,
    path: String,
    label: String,
    items: Vec<Value>,
    hint: String,
    more: bool,
    scroll: usize,
    area: Rect,
    monitor: Monitor,
    width: i32,
    left: bool,
}
impl Level {
    fn visible(&self) -> usize {
        ROWS.min(
            ((self.monitor.area.h - self.monitor.px(48)).max(0) / self.monitor.px(32).max(1))
                as usize,
        )
        .max(1)
    }
    fn fit(&mut self, anchor: Rect) {
        self.origin = anchor;
        let m = self.monitor;
        let h = m.px(44) + m.px(32) * self.items.len().clamp(1, self.visible()) as i32;
        self.area = place(m.area, anchor, self.width, h, m.px(4), self.left);
        self.left = self.area.x < anchor.x;
    }
    fn hit(&self, index: Option<usize>) -> Hit {
        Hit::Branch(self.anchor.window().into(), self.token, index)
    }
    fn row(&self, index: usize) -> Option<Rect> {
        let offset = index.checked_sub(self.scroll)?;
        let m = self.monitor;
        (offset < self.visible() && index < self.items.len()).then(|| Rect {
            x: self.area.x,
            y: self.area.y + m.px(38) + m.px(32) * offset as i32,
            w: self.area.w,
            h: m.px(32),
        })
    }
    fn picked(&self, index: Option<usize>) -> Option<(&str, bool)> {
        match index {
            None => Some((&self.path, true)),
            Some(i) => self
                .items
                .get(i)
                .map(|v| (strval(v, "path"), v["isDir"] == true)),
        }
    }
}

// Make room for a short chain before opening the first level. Choosing the
// side once also avoids alternating back over the just-opened parent.
fn column(m: Monitor, anchor: Rect) -> (i32, bool) {
    let left = anchor.x - m.area.x;
    let right = m.area.x + m.area.w - anchor.x - anchor.w;
    let space = right.max(left);
    let count = if space >= m.px(178) * 3 {
        3
    } else if space >= m.px(192) * 2 {
        2
    } else {
        1
    };
    (
        (space / count).clamp(m.px(178), m.px(254)),
        left > right && right < m.px(230) * 3,
    )
}
fn place(
    screen: Rect,
    anchor: Rect,
    width: i32,
    height: i32,
    overlap: i32,
    prefer_left: bool,
) -> Rect {
    let right = anchor.x + anchor.w - overlap;
    let left = anchor.x + overlap - width;
    let x = if (prefer_left && left >= screen.x)
        || (right + width > screen.x + screen.w
            && anchor.x - screen.x > screen.x + screen.w - right)
    {
        left
    } else {
        right
    };
    Rect {
        x,
        y: anchor.y - overlap,
        w: width,
        h: height,
    }
    .clip(screen)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cascade_stays_on_its_monitor_and_contacts_the_anchor() {
        for scale in [1., 1.25, 1.5, 2.] {
            let m = Monitor {
                scale,
                area: Rect {
                    x: 1400,
                    y: 120,
                    w: 980,
                    h: 740,
                },
            };
            for x in [1400, 1710, 2300] {
                let a = Rect {
                    x,
                    y: 768,
                    w: 75,
                    h: 62,
                };
                let (width, left) = column(m, a);
                let b = place(m.area, a, width, m.px(396), m.px(4), left);
                assert_eq!(b, b.clip(m.area));
                assert!(b.intersects(a));
                if x == 2300 {
                    assert!(b.x < a.x)
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Cascade {
    levels: Vec<Level>,
    due: Option<(Instant, usize, Option<Hit>)>,
    cursor: Option<Hit>,
    last: Option<Hit>,
}
impl Cascade {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.due.as_ref().map(|v| v.0)
    }
    pub(super) fn len(&self) -> usize {
        self.levels.len()
    }
    fn find(&self, token: u64) -> Option<usize> {
        self.levels.iter().position(|p| p.token == token)
    }
    fn hide_after(&mut self, depth: usize) -> bool {
        self.due = None;
        if self.levels.len() <= depth {
            return false;
        }
        self.levels.truncate(depth);
        if let Some(Hit::Branch(_, token, _)) = &self.cursor
            && self.find(*token).is_none()
        {
            self.cursor = None
        }
        true
    }
    pub(super) fn entry(&self, h: &Hit) -> Option<(&str, bool)> {
        let Hit::Branch(_, n, index) = h else {
            return None;
        };
        self.levels.get(self.find(*n)?)?.picked(*index)
    }
    pub(super) fn hovered_item(&self, h: &Hit) -> Option<&Value> {
        let Hit::Branch(_, token, Some(i)) = h else {
            return None;
        };
        self.levels.get(self.find(*token)?)?.items.get(*i)
    }
    pub(super) fn destination(&self, h: &Hit) -> Option<String> {
        let Hit::Branch(_, n, index) = h else {
            return None;
        };
        let p = &self.levels[self.find(*n)?];
        let (path, dir) = p.picked(*index)?;
        Some(if dir { path.to_owned() } else { p.path.clone() })
    }
    fn anchor(&self, hit: &Hit) -> Option<Rect> {
        let Hit::Branch(_, token, Some(i)) = hit else {
            return None;
        };
        self.levels[self.find(*token)?].row(*i)
    }
}

impl Scene {
    pub(super) fn reset_folders(&mut self) {
        self.redraw |= self.cascade.hide_after(0);
        self.cascade.last = None;
    }
    pub(super) fn point_folder(&mut self, h: Option<&Hit>) {
        if self.cascade.last.as_ref() == h {
            return;
        }
        self.cascade.last = h.cloned();
        self.cascade.cursor = None;
        let keep = match h {
            Some(Hit::Branch(_, n, _)) => self.cascade.find(*n).map_or(0, |i| i + 1),
            _ => 0,
        };
        let parent = self
            .cascade
            .levels
            .get(keep)
            .is_some_and(|p| Some(&p.anchor) == h);
        let folder = match h {
            Some(Hit::Item(win, _, key))
                if !win.is_empty()
                    && !widgets::collection(self.spec(win))
                    && self.spec(win)["expandFolders"] != false
                    && (!self.dragging || !self.selected.contains(key)) =>
            {
                let item = self.item(key);
                item["isDir"] == true && item["attributes"].as_u64().unwrap_or(0) & 0x441400 == 0
            }
            Some(hit @ Hit::Branch(_, _, Some(_))) => {
                self.cascade.entry(hit).is_some_and(|(_, is_dir)| is_dir)
            }
            _ => false,
        };
        let t = Instant::now();
        self.cascade.due = if parent {
            None
        } else if folder && keep < MAX_DEPTH {
            Some((t + DWELL, keep, h.cloned()))
        } else if keep < self.cascade.len() {
            Some((t + CROSS, keep, None))
        } else {
            None
        };
    }
    pub(super) fn tick_folders(&mut self, now: Instant) {
        if self.cascade.deadline().is_some_and(|t| now >= t)
            && let Some((_, keep, next)) = self.cascade.due.take()
        {
            self.redraw |= self.cascade.hide_after(keep);
            if let Some(h) = next
                && self.cascade.last.as_ref() == Some(&h)
                && (self.pressed.is_none() || self.dragging)
            {
                self.open_branch(h, false)
            }
        }
    }
    pub(super) fn open_branch(&mut self, hit: Hit, keyboard: bool) {
        if self
            .waiting
            .values()
            .filter(|r| matches!(r, Reply::Children))
            .count()
            >= 2
        {
            // Do not keep waking the desktop on a stalled network share.
            // The next pointer visit can try again.
            if keyboard {
                self.note(t(
                    "文件操作较多，请稍后重试。",
                    "Too many file operations. Try again shortly.",
                ))
            }
            return;
        }
        let Some(anchor) = self
            .cascade
            .anchor(&hit)
            .or_else(|| self.hits.iter().find(|(_, h)| h == &hit).map(|v| v.0))
        else {
            return;
        };
        let (keep, root, path, label) = match &hit {
            Hit::Item(win, g, key) if !win.is_empty() && !self.folded(win) => {
                let item = self.item(key);
                if item["isDir"] != true {
                    return;
                }
                let path = strval(item, "path");
                let root = strval(self.group(g), "root");
                (
                    0,
                    if root.is_empty() { path } else { root },
                    path,
                    strval(item, "name"),
                )
            }
            Hit::Branch(_, token, Some(i)) => {
                let Some(level) = self.cascade.find(*token) else {
                    return;
                };
                let p = &self.cascade.levels[level];
                let Some(row) = p.items.get(*i).filter(|v| v["isDir"] == true) else {
                    return;
                };
                (
                    level + 1,
                    p.root.as_str(),
                    strval(row, "path"),
                    strval(row, "name"),
                )
            }
            _ => return,
        };
        if keep >= MAX_DEPTH || path.is_empty() {
            return;
        }
        let m = self.screens[self.spec_screen(self.spec(hit.window()))];
        let (width, left) = keep
            .checked_sub(1)
            .and_then(|n| self.cascade.levels.get(n))
            .map_or_else(|| column(m, anchor), |p| (p.width, p.left));
        let mut layer = Level {
            root: root.into(),
            path: path.into(),
            label: label.into(),
            anchor: hit,
            origin: anchor,
            width,
            left,
            monitor: m,
            token: self.seq + 1,
            scroll: 0,
            area: Rect::default(),
            items: vec![],
            hint: t("正在读取…", "Loading…").into(),
            more: false,
        };
        self.cascade.hide_after(keep);
        if !self.send(
            json!({"op":"hoverFolder","path":layer.path,"root":layer.root}),
            Reply::Children,
        ) {
            return;
        }
        layer.fit(anchor);
        if keyboard {
            self.cascade.cursor = Some(layer.hit(None))
        }
        self.cascade.levels.push(layer);
        self.redraw = true
    }
    pub(super) fn folder_ready(&mut self, id: u64, mut data: Value, error: Option<String>) {
        let Some(n) = self.cascade.find(id) else {
            return;
        };
        let h = &self.cascade.levels[n].anchor;
        let Some(anchor) = self
            .cascade
            .anchor(h)
            .or_else(|| self.hits.iter().find(|(_, v)| v == h).map(|r| r.0))
        else {
            self.reset_folders();
            return;
        };
        let layer = &mut self.cascade.levels[n];
        layer.hint = error.unwrap_or_else(|| t("此文件夹为空", "This folder is empty").into());
        layer.items = data["items"]
            .as_array_mut()
            .map(std::mem::take)
            .unwrap_or_default();
        layer.more = data["more"] == true;
        layer.fit(anchor);
        if self.cascade.cursor == Some(layer.hit(None)) && !layer.items.is_empty() {
            self.cascade.cursor = Some(layer.hit(Some(0)));
        }
        self.redraw = true;
    }
    pub(super) fn wheel_branch(&mut self, token: u64, delta: i16) {
        let Some(n) = self.cascade.find(token) else {
            return;
        };
        self.cascade.hide_after(n + 1);
        let level = &mut self.cascade.levels[n];
        let max = level.items.len().saturating_sub(level.visible());
        level.scroll = level
            .scroll
            .saturating_add_signed(-(delta.signum() as isize) * 3)
            .min(max);
        self.cascade.cursor = None;
        self.cascade.last = None;
        self.redraw = true;
    }
    pub(super) fn choose_branch(&mut self, h: &Hit, open: bool) {
        let Some((path, folder)) = self.cascade.entry(h) else {
            return;
        };
        if !open && matches!(h, Hit::Branch(_, _, Some(_))) {
            if folder {
                self.open_branch(h.clone(), true)
            } else {
                self.cascade.cursor = Some(h.clone());
                self.redraw = true
            }
            return;
        }
        let req = json!({"op":"run","kind":if folder{"folder"}else{"file"},"data":path});
        self.reset_folders();
        self.send(req, Reply::Action);
    }
    pub(super) fn branch_key(&mut self, key: u16, ctrl: bool) -> bool {
        if self.cascade.levels.is_empty() {
            if key == VK_RIGHT
                && ctrl
                && let Some(h) = self.focus.clone()
                && !h.window().is_empty()
                && self.item(h.key())["isDir"] == true
            {
                self.open_branch(h, true);
                return true;
            }
            return false;
        }
        let n = self.cascade.len() - 1;
        let p = &self.cascade.levels[n];
        let chosen = self
            .cascade
            .cursor
            .as_ref()
            .or(self.hover.as_ref())
            .and_then(|h| match h {
                Hit::Branch(_, token, index) if *token == p.token => *index,
                _ => None,
            });
        match key {
            VK_ESCAPE => self.reset_folders(),
            VK_LEFT | VK_BACK => {
                let h = p.anchor.clone();
                self.cascade.hide_after(n);
                self.cascade.cursor = (n > 0).then_some(h);
            }
            VK_RIGHT | VK_RETURN => {
                if let Some(i) = chosen {
                    let h = p.hit(Some(i));
                    self.choose_branch(&h, key == VK_RETURN)
                } else if key == VK_RETURN {
                    let h = p.hit(None);
                    self.choose_branch(&h, true)
                }
            }
            VK_DOWN | VK_UP | VK_NEXT | VK_PRIOR | VK_HOME | VK_END => {
                let end = p.items.len().saturating_sub(1);
                if !p.items.is_empty() {
                    let amount = p.visible();
                    let dest = match key {
                        VK_HOME => 0,
                        VK_END => end,
                        VK_UP => chosen.map_or(end, |i| i.saturating_sub(1)),
                        VK_PRIOR => chosen.unwrap_or(0).saturating_sub(amount),
                        VK_NEXT => chosen.unwrap_or(0).saturating_add(amount).min(end),
                        _ => chosen.map_or(0, |i| (i + 1).min(end)),
                    };
                    self.cascade.cursor = Some(p.hit(Some(dest)));
                    self.cascade.levels[n].scroll =
                        p.scroll.clamp((dest + 1).saturating_sub(amount), dest);
                }
            }
            VK_SPACE if chosen.is_some() => {
                let args = json!({"op":"preview","items":p.items,"index":chosen,"source":crate::desktop_look::Source::capture(self.hwnd)});
                if !self.preview {
                    self.preview = self.send(args, Reply::Preview);
                }
            }
            VK_C if ctrl && chosen.is_some() => {
                let args =
                    json!({"op":"copy","paths":[p.items[chosen.unwrap()]["path"]],"cut":false});
                self.send(args, Reply::Action);
            }
            VK_DELETE | VK_F2 | VK_X | VK_V if chosen.is_some() => return true,
            _ => {
                self.reset_folders();
                return false;
            }
        }
        self.cascade.due = None;
        self.redraw = true;
        true
    }
}
