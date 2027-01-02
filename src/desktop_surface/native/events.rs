use super::*;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
pub(super) struct Press {
    pub(super) hit: Option<Hit>,
    branch_source: Option<String>,
    // Remember the source before a hover can switch tabs.
    reference: bool,
    drag_ctrl: bool,
    start: (i32, i32),
    prior: HashSet<String>,
    flags: usize,
    rect: Option<Rect>,
    scroll: i32,
    select_on_click: bool,
}
enum DropPlan<'a> {
    Ignore,
    Reject(&'static str),
    Shelf,
    Recycle,
    Arrange(&'a str),
    Transfer { dir: &'a str, moving: bool },
}

// Only a drag originating in a real desktop folder is a move by default.
// References are copy-only. Outside sources retain their OLE behaviour.
fn move_on_drop(internal: bool, reference: bool, flags: usize) -> bool {
    !reference && flags & CTRL == 0 && (internal || flags & SHIFT != 0)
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
        self.reset_folders();
        self.cancel_gesture();
        self.focus = None;
        self.anchor = None;
        self.hover = None;
        self.selected.clear();
        self.data["hidden"] = (!self.hidden()).into();
        self.invalidate_all();
        self.save();
    }
    pub(super) fn raise(&mut self, id: &str) {
        if self.visit.is_some() {
            return;
        }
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
        self.reset_folders();
        let old = self.active(id).to_owned();
        if !array(&self.spec(id)["ids"]).iter().any(|v| v == key) {
            return;
        }
        if let Some(p) = self.visit.as_mut() {
            p.tabs.insert(id.to_owned(), key.to_owned());
        } else if let Some(win) = self.spec_mut(id) {
            win["selectedGroupId"] = key.into();
        }
        if let Some(view) = self.views.get_mut(id) {
            view.offsets.insert(old, view.scroll);
            view.scroll = view.offsets.get(key).copied().unwrap_or_default();
            view.query.clear();
            view.surrogate = None;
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
        if self.visit.is_some() {
            return;
        }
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
        if widgets::collection_key(h.key()) {
            let kind = if h.group() == "activity" {
                "locate"
            } else if self.item(h.key())["isDir"] == true {
                "folder"
            } else {
                "file"
            };
            self.collection_action(h.key(), kind);
            return;
        }
        if h.key() == BIN {
            self.send(json!({"op":"openBin"}), Reply::Action);
            return;
        }
        let item = self.item(h.key());
        let path = strval(item, "path").to_owned();
        if path.is_empty() {
            return;
        }
        if self.visit.is_some() && item["isDir"] == true {
            self.open_branch(h.clone(), true);
            return;
        }
        if item["isDir"] == true && h.group() != DESK && !self.pin(h.group()) {
            self.browse(h.group(), &path);
            return;
        }
        self.send(
            json!({"op":"run","kind":if item["isDir"]==true{"folder"}else{"file"},"data":path}),
            Reply::Action,
        );
    }
    pub(super) fn preview(&mut self, h: &Hit) {
        if h.key().is_empty() || h.key() == BIN {
            return;
        }
        let source = crate::desktop_look::Source::capture(self.hwnd);
        if h.group() == "shelf" {
            let mut args =
                json!({"op":"preview","index":0,"items":[self.item(h.key())],"source":source});
            match self.stash.ticket(&[h.key().to_owned()]) {
                Ok(ticket) => args["shelf"] = ticket,
                Err(e) => {
                    self.note(e);
                    return;
                }
            }
            if self.preview {
                args["op"] = "previewSelection".into();
                if self.send(args, Reply::Action) {
                    crate::desktop_look::recall(source);
                }
            } else {
                self.preview = self.send(args, Reply::Preview);
            }
            return;
        }
        let mut entries = self.visible_items(h.window(), h.group());
        if h.group() == "activity" {
            entries.retain(|i| widgets::usable(i));
        }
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
            .map(|n| entries[*n])
            .collect();
        let mut args = json!({"op":"preview","index":pos-start,"items":items,"source":source});
        if self.preview {
            args["op"] = "previewSelection".into();
            if self.tx.try_send(args).is_err() {
                self.note(t(
                    "文件操作较多，请稍后重试。",
                    "Too many file operations. Try again shortly.",
                ));
                return;
            }
            crate::desktop_look::recall(source);
        } else {
            self.preview = self.send(args, Reply::Preview);
        }
    }
    pub(super) fn copy(&mut self, cut: bool) {
        let paths = self.list_paths();
        if !paths.is_empty() {
            self.send_paths(json!({"op":"copy","paths":paths,"cut":cut}), Reply::Action);
        }
    }
    pub(super) fn paste(&mut self, dir: &str) {
        if !dir.is_empty() {
            self.send(json!({"op":"paste","path":dir}), Reply::Files);
        }
    }
    pub(super) fn recycle(&mut self) {
        if self.selected.iter().any(|k| widgets::collection_key(k)) {
            return;
        }
        let paths = self.list_paths();
        if !paths.is_empty() {
            self.send(json!({"op":"recycle","paths":paths}), Reply::Files);
        }
    }
    fn set_hover(&mut self, h: Option<Hit>) {
        if !self.dragging && !self.foreign && self.pressed.is_none() {
            self.point_folder(h.as_ref());
        }
        if self.hover == h {
            return;
        }
        self.item_tip = None;
        self.hint_at = match &h {
            Some(Hit::Tool(..)) => Some(Instant::now() + Duration::from_millis(640)),
            Some(Hit::Item(..) | Hit::Branch(_, _, Some(_)))
                if self.tips_enabled
                    && !self.dragging
                    && self.pressed.is_none()
                    && !self.foreign =>
            {
                Some(Instant::now() + item_tip::DWELL)
            }
            _ => None,
        };
        if let Some(old) = self.hover.take() {
            self.invalidate(old.window());
        }
        if let Some(new) = &h {
            self.invalidate(new.window());
        }
        self.hover = h;
    }
    fn feedback(&mut self, mut h: Option<Hit>) {
        self.cancel_item_tip();
        self.rearm_fold();
        if let Some(dest) = &h
            && self.spec(dest.window())["kind"] == "shelf"
        {
            h = Some(Hit::Body(dest.window().to_owned()));
        }
        self.point_folder(h.as_ref());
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
        self.reset_folders();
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
                    let (min_w, min_h) =
                        if let Some((_, _, w, h)) = widgets::dimensions(self.spec(&win)) {
                            (w, h)
                        } else {
                            (380, 206)
                        };
                    r.w = (r.w + dx).clamp(m.px(min_w).min(m.area.w), m.area.w);
                    r.h = (r.h + dy).clamp(m.px(min_h).min(m.area.h), m.area.h);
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
            Some(Hit::Item(..)) | Some(Hit::Branch(..)) => {
                if matches!(p.hit, Some(Hit::Branch(..))) && p.branch_source.is_none() {
                    return;
                }
                if (self.visit.is_some() || !self.scoped)
                    && files::drag::held(self.hwnd)
                    && (self.visit.is_some() || files::drag::outside(self.hwnd, false))
                {
                    if self.native_drag.is_none() {
                        let paths = p
                            .branch_source
                            .as_ref()
                            .map_or_else(|| self.list_paths(), |path| vec![path.clone()]);
                        if !paths.is_empty()
                            && self
                                .send_paths(json!({"op":"drag","paths":paths}), Reply::NativeDrag)
                        {
                            self.native_drag = Some(self.seq);
                        }
                    }
                    return;
                }
                if self.visit.is_none() {
                    self.feedback(hit);
                }
            }
            Some(Hit::Tab(..)) => {
                self.redraw = true;
            }
            None | Some(Hit::Body(_)) => {
                if p.hit
                    .as_ref()
                    .is_some_and(|h| widgets::dimensions(self.spec(h.window())).is_some())
                {
                    return;
                }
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
        let Some(mut p) = self.pressed.take() else {
            return;
        };
        let moving = self.moving.take();
        let dragged = self.dragging;
        if self.visit.is_some()
            && dragged
            && matches!(p.hit, Some(Hit::Item(..) | Hit::Branch(..) | Hit::Tab(..)))
        {
            // A release that beats asynchronous source validation must never
            // fall through to desktop rearrangement or an internal move.
            self.clear_drag();
            self.reset_folders();
            return;
        }
        if dragged && matches!(p.hit, Some(Hit::Item(..) | Hit::Branch(..))) {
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
                Some(Hit::Item(..) | Hit::Branch(..)) => {
                    if matches!(p.hit, Some(Hit::Item(..))) || p.branch_source.is_some() {
                        let paths = p
                            .branch_source
                            .take()
                            .map_or_else(|| self.list_paths(), |path| vec![path]);
                        self.deliver(Some(&p), hit.as_ref(), paths, flags);
                    }
                    self.reset_folders();
                    self.set_hover(None);
                }
                Some(Hit::Tab(w, g)) => {
                    if let Some(Hit::Tab(dest, b)) = hit
                        && &dest == w
                        && g != &b
                        && let Some(ids) = self.spec_mut(w).and_then(|s| s["ids"].as_array_mut())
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
                _ => {}
            }
            return;
        }
        if hit != p.hit {
            return;
        }
        match hit {
            Some(Hit::Tool(win, name)) => self.tool(&win, name),
            Some(h @ Hit::Branch(..)) => self.choose_branch(&h, false),
            Some(Hit::Tab(win, id)) => self.switch(&win, &id, true),
            Some(h @ Hit::Item(..)) if p.select_on_click => self.select(h, p.flags & CTRL),
            _ => {}
        }
    }
    pub(super) fn reference_drag(&self, h: &Hit) -> bool {
        if widgets::collection_key(h.key())
            || self.pin(h.group())
            || self.pin(self.active(h.window()))
        {
            return true;
        }
        // The board filter can combine results from several tabs. Picking
        // up a normal item must not move a selected search reference too.
        self.selected.len() > 1
            && !h.key().is_empty()
            && self.filtered_selection().is_some_and(|order| {
                order
                    .items
                    .iter()
                    .any(|row| self.selected.contains(row.key()) && self.pin(row.group))
            })
    }
    // The badge and the release event resolve the same target. This path
    // also runs during paint, so only consult the in-memory desktop model.
    fn drop_plan<'a>(
        &'a self,
        origin: Option<&Press>,
        hit: Option<&'a Hit>,
        flags: usize,
    ) -> DropPlan<'a> {
        if self.visit.is_some() {
            return DropPlan::Ignore;
        }
        let src = origin.and_then(|p| p.hit.as_ref());
        let win = hit.map_or("", Hit::window);
        let target = hit.map_or("", Hit::key);
        if self.spec(win)["kind"] == "shelf" {
            return if src.is_some_and(|h| h.group() == "shelf") {
                DropPlan::Ignore
            } else {
                DropPlan::Shelf
            };
        }
        if desktop_data::utility_card(self.spec(win)) {
            return DropPlan::Ignore;
        }
        let mut group = hit.map_or("", Hit::group);
        if group.is_empty() {
            group = if win.is_empty() {
                DESK
            } else {
                self.active(win)
            };
        }
        if group.is_empty() {
            return DropPlan::Ignore;
        }
        let branch = matches!(hit, Some(Hit::Branch(..)));
        let folder = !target.is_empty() && self.item(target)["isDir"] == true;
        if self.pin(group) && !branch && !folder {
            return DropPlan::Reject(t("请拖到实际文件夹中。", "Drop onto a folder."));
        }
        let reference = origin.is_some_and(|p| p.reference);
        if target == BIN && src.is_none_or(|s| s.key() != BIN) {
            return if reference {
                DropPlan::Reject(t("请先打开文件所在位置。", "Open the file location first."))
            } else {
                DropPlan::Recycle
            };
        }
        let folder = folder && !self.selected.contains(target);
        if src.is_some_and(|s| s.group() == group) && !folder && !branch && flags & CTRL == 0 {
            return DropPlan::Arrange(group);
        }
        let dir = if let Some(h @ Hit::Branch(..)) = hit {
            self.cascade.destination(h).unwrap_or_default()
        } else if folder {
            strval(self.item(target), "path")
        } else {
            strval(self.group(group), "path")
        };
        if dir.is_empty() {
            return DropPlan::Ignore;
        }
        DropPlan::Transfer {
            dir,
            moving: move_on_drop(src.is_some(), reference, flags),
        }
    }
    pub(super) fn drag_hint(&self) -> Option<(&'static str, usize, bool)> {
        let p = self.pressed.as_ref()?;
        if !self.dragging || self.band.is_some() || self.visit.is_some() {
            return None;
        }
        let count = match &p.hit {
            Some(Hit::Branch(..)) => 1,
            Some(Hit::Item(..)) => self.selected.len(),
            _ => return None,
        };
        let flags = if p.drag_ctrl { CTRL } else { 0 };
        let label = match self.drop_plan(Some(p), self.drop.as_ref(), flags) {
            DropPlan::Transfer { moving: true, .. } => t("移动", "Move"),
            DropPlan::Transfer { moving: false, .. } => t("复制", "Copy"),
            DropPlan::Arrange(_) => t("调整位置", "Reposition"),
            DropPlan::Shelf => t("暂存", "Shelf"),
            DropPlan::Recycle => t("回收站", "Recycle Bin"),
            DropPlan::Reject(_) | DropPlan::Ignore => {
                return Some((t("不可放置", "Cannot drop here"), count, false));
            }
        };
        Some((label, count, true))
    }
    fn deliver(
        &mut self,
        origin: Option<&Press>,
        hit: Option<&Hit>,
        paths: Vec<String>,
        flags: usize,
    ) {
        let src = origin.and_then(|p| p.hit.as_ref());
        match self.drop_plan(origin, hit, flags) {
            DropPlan::Ignore => {}
            DropPlan::Reject(reason) => self.note(reason),
            DropPlan::Shelf => {
                if !paths.is_empty() {
                    self.stash.add(paths);
                }
            }
            DropPlan::Recycle => {
                if !paths.is_empty() && (src.is_some() || self.confirm_drop(paths.len())) {
                    self.send(json!({"op":"recycle","paths":paths}), Reply::Files);
                }
            }
            DropPlan::Arrange(group) => {
                let Some(src) = src else {
                    return;
                };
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
                } else if let Some(hit) = hit
                    && self.effective_spec(self.spec(hit.window()))["itemOrderLocked"] != true
                {
                    let group = group.to_owned();
                    self.arrange(&group, hit.key());
                }
            }
            DropPlan::Transfer { dir, moving } => {
                if paths.is_empty() || paths.iter().any(|p| data_key(p) == data_key(dir)) {
                    return;
                }
                let mode = if moving { "move" } else { "copy" };
                let args = json!({"op":"transfer","path":dir,"paths":paths,"mode":mode});
                if src.is_some_and(|h| widgets::collection_key(h.key())) {
                    self.send_paths(args, Reply::Files);
                } else {
                    self.send(args, Reply::Files);
                }
            }
        }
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
                self.deliver(None, h.as_ref(), paths, flags);
                self.reset_folders();
                self.set_hover(None);
            }
            _ => {
                self.clear_drag();
                self.reset_folders();
                self.set_hover(None);
            }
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
        if self.weather_key(k, ctrl) || self.branch_key(k, ctrl) {
            return;
        }
        let focus = self.focus.clone();
        let win = focus.as_ref().map_or("", Hit::window).to_string();
        if desktop_data::utility_card(self.spec(&win)) {
            let shelf = self.spec(&win)["kind"] == "shelf";
            match k {
                VK_DELETE if shelf => {
                    self.remove_from_shelf();
                    return;
                }
                VK_V if shelf && ctrl => {
                    self.stash.paste();
                    return;
                }
                VK_F5 => {
                    if shelf {
                        self.stash.refresh();
                    } else if self.spec(&win)["kind"] == "activity" {
                        self.feed.refresh();
                    }
                    self.reschedule_widgets();
                    self.invalidate(&win);
                    return;
                }
                VK_DELETE | VK_F2 | VK_BACK => return,
                VK_X | VK_V | VK_N | VK_F if ctrl => return,
                _ => {}
            }
        }
        let group = if win.is_empty() {
            DESK
        } else {
            self.active(&win)
        }
        .to_owned();
        let folder = strval(self.group(&group), "path").to_string();
        if self.pin(&group)
            && ((k == VK_DELETE && !self.views.get(&win).is_some_and(|v| !v.query.is_empty()))
                || k == VK_F2
                || (ctrl && matches!(k, VK_X | VK_V | VK_N)))
        {
            self.note(t("请先打开文件所在位置。", "Open the file location first."));
            return;
        }
        if k == VK_F5 {
            self.refresh_icons();
            return;
        }
        if self.pin(&group) && ctrl && matches!(k, VK_PRIOR | VK_NEXT) {
            self.turn_search(&win, k == VK_NEXT);
            return;
        }
        if self.views.get(&win).is_some_and(|v| !v.query.is_empty()) {
            match k {
                VK_ESCAPE | VK_BACK | VK_DELETE => {
                    use unicode_segmentation::UnicodeSegmentation;
                    if let Some(view) = self.views.get_mut(&win) {
                        if k == VK_ESCAPE {
                            view.query.clear();
                        } else if k == VK_DELETE {
                            view.query = " ".into();
                        } else if view.query.len() > 1
                            && let Some((at, _)) = view.query.grapheme_indices(true).next_back()
                        {
                            view.query.truncate(at.max(1));
                        }
                    }
                    self.reset_query_selection(&win);
                    return;
                }
                VK_RETURN => {
                    self.navigate_item(&win, VK_HOME, 0);
                    return;
                }
                VK_SPACE => {
                    if let Some(item) = focus.as_ref().filter(|h| self.selected.contains(h.key())) {
                        self.preview(item);
                    }
                    return;
                }
                _ => {}
            }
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
                        self.send_paths(
                            json!({"op":"run","kind":"text","data":data}),
                            Reply::Action,
                        );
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
            VK_A if ctrl => self.select_all(&win, &group),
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
                self.desktop_page(if k == VK_NEXT {
                    self.page.saturating_add(1)
                } else {
                    self.page.saturating_sub(1)
                });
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
            VK_HOME | VK_END | VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_TAB | VK_PRIOR
            | VK_NEXT => self.navigate_item(&win, k, flags),
            _ => {}
        }
    }
    pub(super) fn input(&mut self, msg: u32, flags: usize, pt: isize, delta: i16) {
        if !matches!(msg, WM_MOUSEMOVE | WM_MOUSELEAVE) {
            self.cancel_item_tip();
        }
        let x = pt as i16 as i32;
        let y = (pt >> 16) as i16 as i32;
        if matches!(msg, WM_KEYDOWN | WM_KEYUP) && pt as u16 == VK_CONTROL {
            if let Some(p) = self.pressed.as_mut() {
                p.drag_ctrl = flags & CTRL != 0;
                self.redraw |= self.dragging;
            }
            return;
        }
        if msg == WM_KEYDOWN {
            if !self.hidden() {
                if let Some(ref h) = self.focus {
                    let win = h.window().to_owned();
                    if matches!(
                        pt as u16,
                        VK_RETURN
                            | VK_DOWN
                            | VK_UP
                            | VK_LEFT
                            | VK_RIGHT
                            | VK_TAB
                            | VK_HOME
                            | VK_END
                            | VK_F
                    ) {
                        self.reveal_for_key(&win);
                    }
                    if pt as u16 == VK_ESCAPE {
                        self.release_keyboard();
                    }
                }
                self.key(pt as u16, flags);
            }
            return;
        }
        if msg == WM_CHAR {
            if flags & (CTRL | ALT) == 0
                && !self.hidden()
                && !(pt == 32
                    && self
                        .focus
                        .as_ref()
                        .is_some_and(|h| self.selected.contains(h.key())))
            {
                self.query_unit(pt as usize);
            }
            return;
        }
        if msg == WM_CANCELMODE {
            self.release_keyboard();
            self.set_hover(None);
            if !self.foreign {
                self.reset_folders()
            }
            if self.pressed.is_some() {
                self.cancel_gesture();
            }
            return;
        }
        if msg == WM_MOUSELEAVE {
            self.set_hover(None);
            return;
        }
        if msg == WM_MOUSEMOVE && self.mouse != (x, y) {
            self.rearm_fold()
        }
        self.mouse = (x, y);
        // A blank gesture was classified while the pointer was over
        // Explorer. It must not turn into a click on an icon newly moved
        // under that position, or finish an unrelated file operation.
        let blank = flags & crate::desktop_canvas::FROM_BLANK != 0;
        if blank && (self.foreign || self.pressed.as_ref().is_some_and(|p| p.hit.is_some())) {
            return;
        }
        let hit = if self.hidden() || blank {
            None
        } else {
            self.hit(x, y)
        };
        let win = hit.as_ref().map_or("", Hit::window).to_string();
        if matches!(
            msg,
            WM_LBUTTONDOWN | WM_RBUTTONUP | WM_LBUTTONDBLCLK | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
        ) && !matches!(hit, Some(Hit::Branch(..)))
        {
            self.reset_folders()
        }
        if matches!(
            msg,
            WM_LBUTTONDOWN
                | WM_LBUTTONUP
                | WM_LBUTTONDBLCLK
                | WM_RBUTTONUP
                | WM_MOUSEMOVE
                | WM_MOUSEWHEEL
        ) && flags & LEFT == 0
        {
            self.release_keyboard();
            self.set_hover(hit.clone());
        }
        if matches!(
            msg,
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL | WM_RBUTTONUP | WM_LBUTTONUP | WM_LBUTTONDBLCLK
        ) {
            self.cancel_item_tip();
        }
        match msg {
            WM_LBUTTONDBLCLK => {
                self.clear_drag();
                if let Some(h) = hit {
                    if matches!(h, Hit::Branch(..)) {
                        self.choose_branch(&h, true);
                    } else if matches!(h, Hit::Header(_)) && self.visit.is_none() {
                        self.toggle_fold(&win);
                    } else if !h.key().is_empty() {
                        if !widgets::collection_key(h.key())
                            && flags & SHIFT != 0
                            && self.item(h.key())["isDir"] == true
                        {
                            let path = strval(self.item(h.key()), "path").to_owned();
                            self.send(
                                json!({"op":"run","kind":"folder","data":path}),
                                Reply::Action,
                            );
                        } else {
                            self.open(&h)
                        }
                    }
                } else if self.visit.is_none() && self.data["layout"]["hideOnDoubleClick"] != false
                {
                    self.toggle()
                }
            }
            WM_LBUTTONDOWN if !self.hidden() => {
                self.native_drag = None;
                let prior = self.selected.clone();
                let mut select_on_click = false;
                self.raise(&win);
                let mut branch_source = None;
                if let Some(h @ Hit::Branch(_, _, row)) = hit.as_ref() {
                    if row.is_some() {
                        branch_source = self.cascade.entry(h).map(|(p, _)| p.to_owned())
                    }
                } else if let Some(h) = hit.as_ref().filter(|h| !h.key().is_empty()) {
                    // Ctrl-click toggles on release. Toggling a selected item
                    // on mouse-down would remove it from a Ctrl-drag batch.
                    if flags & SHIFT != 0 || !self.selected.contains(h.key()) {
                        self.select(h.clone(), flags);
                    } else {
                        select_on_click = true;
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
                let rect = self.full_bounds(&win);
                let scroll = self.views.get(&win).map_or(0, |v| v.scroll);
                let reference = hit.as_ref().is_some_and(|h| self.reference_drag(h));
                self.pressed = Some(Press {
                    hit,
                    branch_source,
                    reference,
                    drag_ctrl: flags & CTRL != 0,
                    start: (x, y),
                    prior,
                    flags,
                    rect,
                    scroll,
                    select_on_click,
                });
            }
            WM_MOUSEMOVE if !self.hidden() => {
                if let Some(press) = self.pressed.as_mut()
                    && flags & LEFT != 0
                {
                    press.drag_ctrl = flags & CTRL != 0;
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
                        Some(Hit::Item(..) | Hit::Branch(..))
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
                if matches!(hit, Some(Hit::Branch(..))) {
                    self.reset_folders();
                    return;
                }
                if let Some(h) = &hit
                    && !h.key().is_empty()
                {
                    if !self.selected.contains(h.key()) {
                        self.select(h.clone(), 0);
                    }
                } else {
                    self.selected.clear();
                    self.anchor = None;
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
                if let Some(Hit::Branch(_, token, _)) = hit {
                    self.wheel_branch(token, delta);
                    return;
                }
                if self.folded(&win) {
                    return;
                }
                if crate::weather::is_widget(self.spec(&win)) {
                    self.weather_scroll(
                        &win,
                        if msg == WM_MOUSEHWHEEL {
                            -i32::from(delta)
                        } else {
                            i32::from(delta)
                        },
                    );
                } else if matches!(hit, Some(Hit::Tab(..))) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop() -> (Scene, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::sync_channel(8);
        let mut s = Scene::new(tx, true, 0, None);
        rx.try_recv().unwrap(); // initial listing request
        s.data = json!({
            "layout": {"windows": [
                {"id":"board","selectedGroupId":"apps","ids":["apps","next","pins"]},
                {"id":"shelf","kind":"shelf"}
            ]},
            "groups":[
                {"id":DESK,"kind":"desktop","path":"C:\\Desktop","items":[
                    {"id":"link","path":"C:\\Desktop\\App.lnk","isDir":false},
                    {"id":"child","path":"C:\\Desktop\\Sub","isDir":true}
                ]},
                {"id":"apps","kind":"mapped","path":"D:\\Apps","items":[]},
                {"id":"next","kind":"mapped","path":"E:\\More","items":[]},
                {"id":"pins","kind":"search","path":"","items":[]}
            ]
        });
        (s, rx)
    }
    fn from(group: &str, reference: bool) -> Press {
        Press {
            hit: Some(Hit::Item(
                if group == DESK {
                    "".into()
                } else {
                    "board".into()
                },
                group.into(),
                "link".into(),
            )),
            branch_source: None,
            reference,
            drag_ctrl: false,
            start: (0, 0),
            prior: HashSet::new(),
            flags: 0,
            rect: None,
            scroll: 0,
            select_on_click: false,
        }
    }
    #[test]
    fn ordinary_drags_move_unless_ctrl_is_held_at_release() {
        let (mut s, rx) = desktop();
        let origin = from(DESK, false);
        let board = Hit::Body("board".into());
        for (keys, mode) in [
            (0, "move"),
            (SHIFT, "move"),
            (CTRL, "copy"),
            (CTRL | SHIFT, "copy"),
        ] {
            s.deliver(
                Some(&origin),
                Some(&board),
                vec![r"C:\Desktop\App.lnk".into(), r"E:\More\Doc.txt".into()],
                keys,
            );
            let req = rx.try_recv().unwrap();
            assert_eq!(req["op"], "transfer");
            assert_eq!(req["mode"], mode);
            assert_eq!(req["path"], r"D:\Apps");
            assert_eq!(req["paths"].as_array().unwrap().len(), 2);
        }
    }
    #[test]
    fn returning_to_desktop_and_switching_tabs_are_moves() {
        let (s, _) = desktop();
        let origin = from("apps", false);
        assert!(matches!(
            s.drop_plan(Some(&origin), None, 0),
            DropPlan::Transfer {
                moving: true,
                dir: r"C:\Desktop"
            }
        ));
        let tab = Hit::Tab("board".into(), "next".into());
        assert!(matches!(
            s.drop_plan(Some(&origin), Some(&tab), 0),
            DropPlan::Transfer {
                moving: true,
                dir: r"E:\More"
            }
        ));
        let shelf = Hit::Body("shelf".into());
        assert!(matches!(
            s.drop_plan(Some(&origin), Some(&shelf), 0),
            DropPlan::Shelf
        ));
        let pins = Hit::Tab("board".into(), "pins".into());
        assert!(matches!(
            s.drop_plan(Some(&origin), Some(&pins), 0),
            DropPlan::Reject(_)
        ));
    }
    #[test]
    fn references_and_unmodified_external_drops_never_move_files() {
        let (s, _) = desktop();
        let protected = from("pins", true);
        for flags in [0, SHIFT, CTRL, CTRL | SHIFT] {
            assert!(matches!(
                s.drop_plan(Some(&protected), None, flags),
                DropPlan::Transfer { moving: false, .. }
            ));
        }
        assert!(!move_on_drop(false, false, 0));
        assert!(!move_on_drop(false, false, CTRL));
        assert!(move_on_drop(false, false, SHIFT));
        assert!(matches!(
            s.drop_plan(
                Some(&protected),
                Some(&Hit::Item("".into(), DESK.into(), BIN.into())),
                0
            ),
            DropPlan::Reject(_)
        ));
    }
    #[test]
    fn repositioning_icons_does_not_turn_into_a_transfer() {
        let (s, _) = desktop();
        let p = from(DESK, false);
        assert!(matches!(
            s.drop_plan(Some(&p), None, 0),
            DropPlan::Arrange(DESK)
        ));
        assert!(matches!(
            s.drop_plan(Some(&p), None, CTRL),
            DropPlan::Transfer { moving: false, .. }
        ));
        let sub = Hit::Item("".into(), DESK.into(), "child".into());
        assert!(matches!(
            s.drop_plan(Some(&p), Some(&sub), 0),
            DropPlan::Transfer {
                moving: true,
                dir: r"C:\Desktop\Sub"
            }
        ));
    }
    #[test]
    fn ctrl_click_defers_deselection_so_dragging_keeps_every_selected_file() {
        let (mut s, rx) = desktop();
        let item = Hit::Item("".into(), DESK.into(), "link".into());
        let area = Rect {
            x: 0,
            y: 0,
            w: 900,
            h: 650,
        };
        s.screens.push(Monitor { area, scale: 1. });
        s.hits.push((
            Rect {
                x: 2,
                y: 2,
                w: 90,
                h: 70,
            },
            item.clone(),
        ));
        s.select(item.clone(), 0);
        s.selected.insert("child".into());
        let here = 12 | (16 << 16);
        s.input(WM_LBUTTONDOWN, CTRL | LEFT, here, 0);
        assert_eq!(s.selected.len(), 2);
        s.dragging = true;
        s.finish(Some(Hit::Body("board".into())), CTRL);
        let request = rx.try_recv().unwrap();
        assert_eq!(request["mode"], "copy");
        assert_eq!(request["paths"].as_array().unwrap().len(), 2);
        s.input(WM_LBUTTONDOWN, CTRL | LEFT, here, 0);
        assert_eq!(s.selected.len(), 2);
        s.input(WM_LBUTTONUP, CTRL, here, 0);
        assert_eq!(s.selected, HashSet::from(["child".into()]));
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn the_badge_tracks_ctrl_without_pointer_motion() {
        let (mut s, _) = desktop();
        s.dragging = true;
        s.pressed = Some(from(DESK, false));
        s.drop = Some(Hit::Body("board".into()));
        s.selected.insert("link".into());
        assert_eq!(s.drag_hint(), Some((t("移动", "Move"), 1, true)));
        s.input(WM_KEYDOWN, CTRL, VK_CONTROL as isize, 0);
        assert_eq!(s.drag_hint(), Some((t("复制", "Copy"), 1, true)));
        s.input(WM_KEYUP, 0, VK_CONTROL as isize, 0);
        assert_eq!(s.drag_hint(), Some((t("移动", "Move"), 1, true)));
        s.clear_drag();
        assert_eq!(s.drag_hint(), None);
    }
}
