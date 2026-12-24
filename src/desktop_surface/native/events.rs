use super::*;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
pub(super) struct Press {
    pub(super) hit: Option<Hit>,
    start: (i32, i32),
    prior: HashSet<String>,
    flags: usize,
    rect: Option<Rect>,
    scroll: i32,
    collapse: bool,
}
impl Scene {
    fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.hits
            .iter()
            .rev()
            .find(|(b, _)| b.contains(x, y))
            .map(|(_, h)| h.clone())
    }
    fn screen(&self, point: (i32, i32)) -> usize {
        self.screens
            .iter()
            .position(|m| m.area.contains(point.0, point.1))
            .unwrap_or(0)
    }
    pub(super) fn toggle(&mut self) {
        self.cancel_gesture();
        self.focus = None;
        self.anchor = None;
        self.hover = None;
        self.selected.clear();
        self.data["hidden"] = (!self.hidden()).into();
        self.invalidate_all();
        self.save();
    }
    fn raise(&mut self, id: &str) {
        if let Some(wins) = self.data["layout"]["windows"].as_array_mut()
            && let Some(i) = wins.iter().position(|v| v["id"] == id)
            && i + 1 < wins.len()
        {
            let v = wins.remove(i);
            wins.push(v);
            self.redraw = true;
        }
    }
    pub(super) fn switch(&mut self, id: &str, key: &str, persist: bool) {
        let old = self.active(id).to_owned();
        if !array(&self.spec(id)["ids"]).iter().any(|v| v == key) {
            return;
        }
        if let Some(win) = self.spec_mut(id) {
            win["selectedGroupId"] = key.into();
        }
        if let Some(view) = self.views.get_mut(id) {
            view.offsets.insert(old, view.scroll);
            view.scroll = view.offsets.get(key).copied().unwrap_or_default();
            view.query.clear();
        }
        self.focus = Some(Hit::Body(id.into()));
        if persist {
            self.selected.clear();
            self.anchor = None;
            self.save();
        }
        self.invalidate(id);
    }
    pub(super) fn browse(&mut self, group: &str, path: &str) {
        if group == DESK || path.is_empty() {
            return;
        }
        let Some(win) = self
            .windows()
            .iter()
            .find(|s| array(&s["ids"]).iter().any(|v| v == group))
            .map(|s| strval(s, "id").to_owned())
        else {
            return;
        };
        self.switch(&win, group, false);
        self.selected.clear();
        self.anchor = None;
        if let Some(v) = self.views.get_mut(&win) {
            v.scroll = 0;
        }
        self.data["layout"]["directories"][group] = path.into();
        self.save();
        self.refresh = Some(Instant::now() + Duration::from_millis(25));
    }
    pub(super) fn open(&mut self, h: &Hit) {
        if h.key() == BIN {
            self.send(json!({"op":"openBin"}), Reply::Action);
            return;
        }
        let item = self.item(h.key());
        let path = strval(item, "path").to_owned();
        if path.is_empty() {
            return;
        }
        if item["isDir"] == true && h.group() != DESK {
            self.browse(h.group(), &path);
            return;
        }
        self.send(
            json!({"op":"run","kind":if item["isDir"]==true{"folder"}else{"file"},"data":path}),
            Reply::Action,
        );
    }
    pub(super) fn preview(&mut self, h: &Hit) {
        if self.preview || h.key().is_empty() || h.key() == BIN {
            return;
        }
        let group = self.group(h.group());
        let entries = array(&group["items"]);
        let mut ids = vec![];
        if self.selected.len() > 1 && self.selected.contains(h.key()) {
            for (i, v) in entries.iter().enumerate() {
                if self.selected.contains(strval(v, "id")) {
                    ids.push(i);
                }
            }
        } else {
            ids.extend(0..entries.len());
        }
        let Some(pos) = ids.iter().position(|i| entries[*i]["id"] == h.key()) else {
            return;
        };
        let start = pos.saturating_sub(255).min(ids.len().saturating_sub(512));
        let items: Vec<_> = ids
            .iter()
            .skip(start)
            .take(512)
            .map(|n| &entries[*n])
            .collect();
        self.preview = self.send(
            json!({"op":"preview","index":pos-start,"items":items}),
            Reply::Preview,
        );
    }
    pub(super) fn copy(&mut self, cut: bool) {
        let paths = self.list_paths();
        if !paths.is_empty() {
            self.send(json!({"op":"copy","paths":paths,"cut":cut}), Reply::Action);
        }
    }
    pub(super) fn paste(&mut self, dir: &str) {
        if !dir.is_empty() {
            self.send(json!({"op":"paste","path":dir}), Reply::Files);
        }
    }
    pub(super) fn recycle(&mut self) {
        let paths = self.list_paths();
        if !paths.is_empty() {
            self.send(json!({"op":"recycle","paths":paths}), Reply::Files);
        }
    }
    fn select(&mut self, h: Hit, flags: usize) {
        let id = h.key();
        if id.is_empty() {
            return;
        }
        let ctrl = flags & CTRL != 0;
        let old = self
            .anchor
            .as_ref()
            .filter(|a| a.group() == h.group() && a.window() == h.window());
        if !ctrl || old.is_none() {
            self.selected.clear();
        }
        if flags & SHIFT != 0
            && let Some(from) = old
        {
            let keys: Vec<_> = array(&self.group(h.group())["items"])
                .iter()
                .map(|i| strval(i, "id").to_owned())
                .collect();
            if let (Some(a), Some(b)) = (
                keys.iter().position(|k| k == from.key()),
                keys.iter().position(|k| k == id),
            ) {
                self.selected
                    .extend(keys[a.min(b)..=a.max(b)].iter().cloned());
            }
        } else if !ctrl || !self.selected.remove(id) {
            self.selected.insert(id.to_owned());
        }
        if flags & SHIFT == 0 {
            self.anchor = Some(h.clone());
        }
        self.focus = Some(h);
        self.invalidate_all();
    }
    fn set_hover(&mut self, h: Option<Hit>) {
        if self.hover == h {
            return;
        }
        if let Some(old) = self.hover.take() {
            self.invalidate(old.window());
        }
        if let Some(new) = &h {
            self.invalidate(new.window());
        }
        self.hover = h;
    }
    fn feedback(&mut self, h: Option<Hit>) {
        let tab = match &h {
            Some(Hit::Tab(win, g)) if self.active(win) != g => h.clone(),
            _ => None,
        };
        if tab.as_ref() != self.tab_wait.as_ref().map(|p| &p.1) {
            self.tab_wait = tab.map(|tab| (Instant::now() + Duration::from_millis(500), tab));
        }
        if self.drop != h {
            if let Some(last) = self.drop.take() {
                self.invalidate(last.window());
            }
            if let Some(dest) = &h {
                self.invalidate(dest.window());
            }
            self.drop = h;
        }
        self.redraw = true;
    }
    // A hover is tentative. Publish only the accepted board's final tab,
    // restoring every other visited board on cancellation or drop elsewhere.
    fn finish_tabs(&mut self, hit: Option<&Hit>) {
        let mut changed = false;
        for (win, old) in std::mem::take(&mut self.visited) {
            if hit.is_some_and(|h| h.window() == win) && (self.active(&win) != old) {
                changed = true;
            } else if self.active(&win) != old {
                self.switch(&win, &old, false);
            }
        }
        if changed {
            self.save();
        }
    }
    pub(super) fn clear_drag(&mut self) {
        self.finish_tabs(None);
        self.pressed = None;
        self.native_drag = None;
        self.band = None;
        self.dragging = false;
        self.foreign = false;
        self.tab_wait = None;
        self.moving = None;

        if let Some(h) = self.drop.take() {
            self.invalidate(h.window());
        }
        self.redraw = true;
    }
    fn cancel_gesture(&mut self) {
        if let Some(p) = &self.pressed
            && self.band.is_some()
        {
            self.selected.clone_from(&p.prior);
        }
        self.clear_drag();
        self.invalidate_all();
    }
    fn drag_to(&mut self, x: i32, y: i32, hit: Option<Hit>) {
        let Some(p) = &self.pressed else { return };
        let dx = x - p.start.0;
        let dy = y - p.start.1;
        if !self.dragging && dx.abs() < 5 && dy.abs() < 5 {
            return;
        }
        self.dragging = true;
        self.redraw = true;
        match p.hit.clone() {
            Some(Hit::Header(win) | Hit::Resize(win)) => {
                if self.effective_spec(self.spec(&win))["windowLocked"] == true {
                    return;
                }
                let Some(mut r) = p.rect else { return };
                if matches!(p.hit, Some(Hit::Resize(_))) {
                    let m = self.screens[self.spec_screen(self.spec(&win))];
                    r.w = (r.w + dx).clamp(m.px(380).min(m.area.w), m.area.w);
                    r.h = (r.h + dy).clamp(m.px(206).min(m.area.h), m.area.h);
                    r = r.clip(m.area);
                } else {
                    r.x += dx;
                    r.y += dy;
                }
                self.moving = Some((win, r));
            }
            Some(Hit::Tool(win, "scroll")) => {
                let Some(v) = self.views.get(&win) else {
                    return;
                };
                let max = v.art.as_ref().map(|a| a.max_scroll).unwrap_or_default();
                let height = self
                    .hits
                    .iter()
                    .find(|(_, h)| h == &Hit::Tool(win.clone(), "scroll"))
                    .map(|(r, _)| r.h)
                    .unwrap_or(v.bounds.h)
                    .max(1);
                let distance = (i64::from(dy) * i64::from(height + max) / i64::from(height)) as i32;
                let target = (p.scroll + distance).clamp(0, max);
                self.views.get_mut(&win).unwrap().scroll = target;
                self.invalidate(&win);
            }
            Some(Hit::Item(..)) => {
                if !self.scoped
                    && files::drag::held(self.hwnd)
                    && files::drag::outside(self.hwnd, false)
                {
                    if self.native_drag.is_none() {
                        let paths = self.list_paths();
                        if !paths.is_empty()
                            && self.send(json!({"op":"drag","paths":paths}), Reply::NativeDrag)
                        {
                            self.native_drag = Some(self.seq);
                        }
                    }
                    return;
                }
                self.feedback(hit);
            }
            Some(Hit::Tab(..)) => {
                self.redraw = true;
            }
            None | Some(Hit::Body(_)) => {
                let area = Rect::between(p.start, (x, y));
                self.band = Some(area);
                let win = p.hit.as_ref().map_or("", Hit::window);
                self.selected = if p.flags & CTRL != 0 {
                    p.prior.clone()
                } else {
                    HashSet::new()
                };
                for (r, h) in &self.hits {
                    if h.window() == win
                        && !h.key().is_empty()
                        && h.key() != BIN
                        && area.intersects(*r)
                    {
                        self.selected.insert(h.key().into());
                        self.focus = Some(h.clone());
                    }
                }
                self.invalidate_all();
            }
            _ => {}
        }
    }
    fn finish(&mut self, hit: Option<Hit>, flags: usize) {
        let Some(p) = self.pressed.take() else { return };
        let moving = self.moving.take();
        let dragged = self.dragging;
        if dragged && matches!(p.hit, Some(Hit::Item(..))) {
            self.finish_tabs(hit.as_ref());
        }
        self.clear_drag();
        if let Some((id, r)) = moving {
            let screen = self.screen(self.mouse);
            let board = self.screens[screen].fractions(r, screen);
            if let Some(spec) = self.spec_mut(&id) {
                spec["board"] = board;
            }
            self.invalidate(&id);
            self.save();
            return;
        }
        if dragged {
            match &p.hit {
                Some(Hit::Item(..)) => {
                    self.deliver(p.hit.as_ref(), hit, self.list_paths(), flags, false)
                }
                Some(Hit::Tab(w, g)) => {
                    if let Some(Hit::Tab(dest, b)) = hit
                        && &dest == w
                        && g != &b
                    {
                        if let Some(ids) = self.spec_mut(w).and_then(|s| s["ids"].as_array_mut())
                            && let (Some(a), Some(i)) = (
                                ids.iter().position(|v| v == g),
                                ids.iter().position(|v| v == &b),
                            )
                        {
                            let tab = ids.remove(a);
                            ids.insert(i, tab);
                            self.invalidate(w);
                            self.save();
                        }
                    }
                }
                _ => {}
            }
            return;
        }
        if hit != p.hit {
            return;
        }
        match hit {
            Some(Hit::Tool(win, name)) => self.tool(&win, name),
            Some(Hit::Tab(win, id)) => self.switch(&win, &id, true),
            Some(h @ Hit::Item(..)) if p.collapse => self.select(h, 0),
            _ => {}
        }
    }
    fn deliver(
        &mut self,
        origin: Option<&Hit>,
        hit: Option<Hit>,
        paths: Vec<String>,
        flags: usize,
        external: bool,
    ) {
        let win = hit.as_ref().map_or("", Hit::window);
        let target = hit.as_ref().map_or("", Hit::key);
        let mut group = hit.as_ref().map_or("", Hit::group);
        if group.is_empty() {
            group = if win.is_empty() {
                DESK
            } else {
                self.active(win)
            };
        }
        if group.is_empty() {
            return;
        }
        if target == BIN && origin.is_none_or(|o| o.key() != BIN) {
            if !paths.is_empty() && (!external || self.confirm_drop(paths.len())) {
                self.send(json!({"op":"recycle","paths":paths}), Reply::Files);
            }
            return;
        }
        let folder = !target.is_empty()
            && self.item(target)["isDir"] == true
            && !self.selected.contains(target);
        if let Some(src) = origin
            && src.group() == group
            && !folder
            && flags & CTRL == 0
        {
            if group == DESK {
                if let Some(spots) = self.grid.moved(
                    &self.data["layout"]["spots"],
                    &self.selected,
                    src.key(),
                    self.mouse,
                ) {
                    self.data["layout"]["spots"] = spots;
                    self.save();
                    self.redraw = true;
                }
            } else if self.effective_spec(self.spec(win))["itemOrderLocked"] != true {
                let group = group.to_owned();
                self.arrange(&group, target);
            }
            return;
        }
        if paths.is_empty() {
            return;
        }
        let dir = if folder {
            strval(self.item(target), "path")
        } else {
            strval(self.group(group), "path")
        }
        .to_owned();
        if dir.is_empty() || paths.iter().any(|p| data_key(p) == data_key(&dir)) {
            return;
        }
        let mode = if flags & CTRL != 0 {
            "copy"
        } else if flags & SHIFT != 0 {
            "move"
        } else if external {
            "copy"
        } else {
            "auto"
        };
        self.send(
            json!({"op":"transfer","path":dir,"paths":paths,"mode":mode}),
            Reply::Files,
        );
    }
    fn confirm_drop(&self, count: usize) -> bool {
        let note = crate::i18n::fmt!("将 {count} 个项目移入回收站？","Move {count} items to the Recycle Bin?";count);
        let text: Vec<u16> = note.encode_utf16().chain(Some(0)).collect();
        unsafe {
            MessageBoxW(
                self.hwnd as _,
                text.as_ptr(),
                windows_sys::core::w!("FileSkiff"),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
            ) == IDYES
        }
    }
    fn arrange(&mut self, group: &str, target: &str) {
        if self.selected.contains(target) {
            return;
        }
        let Some(g) = self.data["groups"]
            .as_array_mut()
            .and_then(|gs| gs.iter_mut().find(|g| g["id"] == group))
        else {
            return;
        };
        let root = g["root"] == g["path"];
        let where_ = strval(g, "path").to_owned();
        let Some(entries) = g["items"].as_array_mut() else {
            return;
        };
        let mut picked = vec![];
        entries.retain(|item| {
            if self.selected.contains(strval(item, "id")) {
                picked.push(item.clone());
                false
            } else {
                true
            }
        });
        let i = entries
            .iter()
            .position(|v| v["id"] == target)
            .unwrap_or(entries.len());
        entries.splice(i..i, picked);
        let ids: Vec<_> = entries.iter().map(|i| i["id"].clone()).collect();
        if root {
            self.data["layout"]["itemOrders"][group] = ids.into();
        } else {
            self.data["layout"]["directoryOrders"][group][&where_] = ids.into();
        }
        self.invalidate_all();
        self.save();
    }
    pub(super) fn external(&mut self, data: Value) {
        if self.hidden() || self.dragging {
            return;
        }
        let x = data["x"].as_i64().unwrap_or(0) as i32;
        let y = data["y"].as_i64().unwrap_or(0) as i32;
        self.mouse = (x, y);
        let h = self.hit(x, y);
        match strval(&data, "phase") {
            "over" => {
                self.foreign = true;
                self.feedback(h);
            }
            "drop" => {
                self.foreign = false;
                let paths = array(&data["items"])
                    .iter()
                    .filter_map(|i| i["path"].as_str().map(str::to_owned))
                    .collect();
                let flags = if data["ctrlKey"] == true {
                    CTRL
                } else if data["shiftKey"] == true {
                    SHIFT
                } else {
                    0
                };
                self.finish_tabs(h.as_ref());
                self.clear_drag();
                self.deliver(None, h, paths, flags, true);
            }
            _ => self.clear_drag(),
        }
    }
}
fn data_key(path: &str) -> String {
    files::path_key(Path::new(path))
}

impl Scene {
    fn key(&mut self, k: u16, flags: usize) {
        let ctrl = flags & CTRL != 0;
        let shift = flags & SHIFT != 0;
        if k == VK_ESCAPE && (self.dragging || self.pressed.is_some()) {
            self.cancel_gesture();
            return;
        }
        if flags & REPEAT != 0 && !matches!(k, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_BACK) {
            return;
        }
        let focus = self.focus.clone();
        let win = focus.as_ref().map_or("", Hit::window).to_string();
        let group = if win.is_empty() {
            DESK
        } else {
            self.active(&win)
        }
        .to_owned();
        let folder = strval(self.group(&group), "path").to_string();
        if k == VK_F5 {
            self.refresh_icons();
            return;
        }
        if matches!(k, VK_ESCAPE | VK_RETURN | VK_BACK | VK_SPACE | VK_DELETE)
            && let Some(view) = self.views.get_mut(&win).filter(|v| !v.query.is_empty())
        {
            match k {
                VK_ESCAPE => {
                    view.query.clear();
                    view.scroll = 0;
                }
                VK_BACK => {
                    if view.query.len() > 1 {
                        view.query.pop();
                        view.scroll = 0;
                    }
                }
                VK_DELETE => {
                    view.query = " ".into();
                    view.scroll = 0;
                }
                VK_RETURN => {
                    if let Some(hit) = self
                        .hits
                        .iter()
                        .find(|(_, h)| h.window() == win && !h.key().is_empty())
                        .map(|(_, h)| h.clone())
                    {
                        self.select(hit, 0);
                    }
                }
                _ => {}
            }
            self.invalidate(&win);
            return;
        }
        match k {
            VK_ESCAPE => {
                self.cancel_gesture();
                self.selected.clear();
                self.focus = None;
                self.anchor = None;
                self.notice = None;
            }
            VK_SPACE | VK_RETURN => {
                if let Some(h) = focus {
                    if k == VK_SPACE {
                        self.preview(&h)
                    } else {
                        self.open(&h)
                    }
                }
            }
            VK_C if ctrl => {
                if shift {
                    let data = self.list_paths().join("\r\n");
                    if !data.is_empty() {
                        self.send(json!({"op":"run","kind":"text","data":data}), Reply::Action);
                    }
                } else {
                    self.copy(false)
                }
            }
            VK_X if ctrl => self.copy(true),
            VK_V if ctrl => self.paste(&folder),
            VK_N if ctrl && shift => self.ask(
                TextAction::New(folder),
                t("新建文件夹", "New folder"),
                false,
            ),
            VK_F if ctrl && !win.is_empty() => self.tool(&win, "search"),
            VK_A if ctrl => {
                self.selected = array(&self.group(&group)["items"])
                    .iter()
                    .map(|v| strval(v, "id").to_owned())
                    .collect();
                self.invalidate_all();
            }
            VK_DELETE if !self.selected.is_empty() => self.recycle(),
            VK_F2 if self.selected.len() == 1 => {
                if let Some(k) = self.selected.iter().next() {
                    let item = self.item(k);
                    if let Some(path) = item["path"].as_str() {
                        let name = strval(item, "name").to_owned();
                        self.ask(
                            TextAction::Rename(path.into()),
                            &name,
                            item["isDir"] != true,
                        );
                    }
                }
            }
            VK_BACK if !win.is_empty() => self.tool(&win, "up"),
            VK_PRIOR | VK_NEXT if win.is_empty() => {
                self.page = if k == VK_NEXT {
                    (self.page + 1).min(self.grid.pages - 1)
                } else {
                    self.page.saturating_sub(1)
                };
                self.selected.clear();
                self.redraw = true;
            }
            VK_APPS => {
                let pt = self.mouse;
                self.menu(focus, pt.0, pt.1)
            }
            VK_TAB | VK_1..=VK_9 if ctrl && !win.is_empty() => {
                let ids = array(&self.spec(&win)["ids"]);
                if ids.is_empty() {
                    return;
                }
                let n = ids.len();
                let pos = ids
                    .iter()
                    .position(|id| id == self.active(&win))
                    .unwrap_or(0);
                let idx = if k == VK_TAB {
                    (pos + if shift { n - 1 } else { 1 }) % n
                } else {
                    (k - VK_1) as usize
                };
                if let Some(id) = ids.get(idx).and_then(Value::as_str).map(str::to_owned) {
                    self.switch(&win, &id, true);
                }
            }
            VK_HOME | VK_END | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_TAB => {
                let cells: Vec<_> = self
                    .hits
                    .iter()
                    .filter(|(_, h)| h.window() == win && !h.key().is_empty())
                    .collect();
                let here = cells.iter().position(|(_, h)| Some(h) == focus.as_ref());
                let target = if k == VK_HOME || here.is_none() {
                    cells.first().copied()
                } else if k == VK_END {
                    cells.last().copied()
                } else if k == VK_TAB {
                    let pos = here.unwrap();
                    cells
                        .get((pos + if shift { cells.len() - 1 } else { 1 }) % cells.len())
                        .copied()
                } else {
                    let current = cells[here.unwrap()].0;
                    cells
                        .into_iter()
                        .filter_map(|p| {
                            let dx = p.0.x - current.x;
                            let dy = p.0.y - current.y;
                            let (d, cross) = match k {
                                VK_LEFT => (-dx, dy),
                                VK_RIGHT => (dx, dy),
                                VK_DOWN => (dy, dx),
                                _ => (-dy, dx),
                            };
                            (d > 0).then_some((d + cross.abs() * 4, p))
                        })
                        .min_by_key(|v| v.0)
                        .map(|v| v.1)
                };
                if let Some((_, h)) = target {
                    self.select(h.clone(), flags);
                }
            }
            _ => {}
        }
    }
    pub(super) fn input(&mut self, msg: u32, flags: usize, pt: isize, delta: i16) {
        let x = pt as i16 as i32;
        let y = (pt >> 16) as i16 as i32;
        if msg == WM_KEYDOWN {
            if !self.hidden() {
                self.key(pt as u16, flags);
            }
            return;
        }
        if msg == WM_CHAR {
            if flags & (CTRL | ALT) == 0
                && let Some(ch) = char::from_u32(pt as u32).filter(|ch| !ch.is_control())
            {
                let win = self.focus.as_ref().map_or("", Hit::window).to_owned();
                if let Some(view) = self
                    .views
                    .get_mut(&win)
                    .filter(|v| !v.query.is_empty() && v.query.len() < 512)
                {
                    view.query.push(ch);
                    view.scroll = 0;
                    self.invalidate(&win);
                }
            }
            return;
        }
        if msg == WM_CANCELMODE {
            if self.pressed.is_some() {
                self.cancel_gesture();
            }
            return;
        }
        if msg == WM_MOUSELEAVE {
            self.set_hover(None);
            return;
        }
        self.mouse = (x, y);
        let hit = if self.hidden() { None } else { self.hit(x, y) };
        let win = hit.as_ref().map_or("", Hit::window).to_string();
        match msg {
            WM_LBUTTONDBLCLK => {
                self.clear_drag();
                if let Some(h) = hit {
                    if !h.key().is_empty() {
                        if flags & SHIFT != 0 && self.item(h.key())["isDir"] == true {
                            let path = strval(self.item(h.key()), "path").to_owned();
                            self.send(
                                json!({"op":"run","kind":"folder","data":path}),
                                Reply::Action,
                            );
                        } else {
                            self.open(&h)
                        }
                    }
                } else if self.data["layout"]["hideOnDoubleClick"] != false {
                    self.toggle()
                }
            }
            WM_LBUTTONDOWN if !self.hidden() => {
                self.native_drag = None;
                let prior = self.selected.clone();
                let mut collapse = false;
                self.raise(&win);
                if let Some(h) = hit.as_ref().filter(|h| !h.key().is_empty()) {
                    if flags & (CTRL | SHIFT) != 0 || !self.selected.contains(h.key()) {
                        self.select(h.clone(), flags);
                    } else {
                        collapse = true;
                        self.focus = Some(h.clone());
                    }
                } else {
                    self.focus = hit.clone();
                    if flags & CTRL == 0 {
                        self.selected.clear();
                        self.anchor = None;
                        self.invalidate_all();
                    }
                }
                let rect = self.views.get(&win).map(|v| v.bounds);
                let scroll = self.views.get(&win).map_or(0, |v| v.scroll);
                self.pressed = Some(Press {
                    hit,
                    start: (x, y),
                    prior,
                    flags,
                    rect,
                    scroll,
                    collapse,
                });
            }
            WM_MOUSEMOVE if !self.hidden() => {
                if self.pressed.is_some() && flags & LEFT != 0 {
                    self.drag_to(x, y, hit)
                } else {
                    self.set_hover(hit)
                }
            }
            WM_LBUTTONUP if !self.hidden() => {
                if !self.scoped
                    && self.dragging
                    && matches!(
                        self.pressed.as_ref().and_then(|p| p.hit.as_ref()),
                        Some(Hit::Item(..))
                    )
                    && !files::drag::drop_here(self.hwnd, x, y)
                {
                    self.cancel_gesture();
                } else {
                    self.finish(hit, flags)
                }
            }
            WM_RBUTTONUP => {
                self.clear_drag();
                if let Some(h) = &hit
                    && !h.key().is_empty()
                {
                    if !self.selected.contains(h.key()) {
                        self.select(h.clone(), 0);
                    }
                } else {
                    self.selected.clear();
                    self.invalidate_all();
                }
                self.focus = hit.clone();
                self.menu(hit, x, y);
            }
            WM_MBUTTONUP => {
                if let Some(Hit::Tab(w, g)) = hit {
                    self.close_tab(&w, &g)
                }
            }
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL if !win.is_empty() => {
                if matches!(hit, Some(Hit::Tab(..))) {
                    self.tool(&win, if delta > 0 { "prev" } else { "next" });
                } else {
                    let metric = self.screens[self.spec_screen(self.spec(&win))];
                    if let Some(v) = self.views.get_mut(&win) {
                        let max = v.art.as_ref().map(|a| a.max_scroll).unwrap_or_default();
                        v.scroll =
                            (v.scroll - i32::from(delta) * metric.px(84) / 120).clamp(0, max);
                        self.invalidate(&win);
                    }
                }
            }
            _ => {}
        }
    }
}
