//! Small layout cards share the desktop window, drag loop and position store.
//! File collections are references. They are never writable directory groups.
use super::*;

pub(super) fn dimensions(spec: &Value) -> Option<(i32, i32, i32, i32)> {
    match strval(spec, "kind") {
        "clock" | "countdown" => Some((300, 172, 224, 124)),
        "shelf" | "activity" => Some((370, 344, 286, 178)),
        "weather" => Some((
            weather::WIDTH,
            weather::HEIGHT,
            weather::MIN_W,
            weather::MIN_H,
        )),
        _ => None,
    }
}
pub(super) fn time_card(spec: &Value) -> bool {
    matches!(strval(spec, "kind"), "clock" | "countdown")
}
pub(super) fn collection(spec: &Value) -> bool {
    matches!(strval(spec, "kind"), "shelf" | "activity")
}
pub(super) fn collection_key(key: &str) -> bool {
    key.starts_with("stash:") || key.starts_with("activity-")
}
pub(super) fn usable(row: &Value) -> bool {
    row["deleted"] != true && row["missing"] != true && !strval(row, "path").is_empty()
}
pub(super) fn label(kind: &str) -> &'static str {
    match kind {
        "shelf" => t("暂存", "Shelf"),
        "activity" => t("监控动态", "Folder activity"),
        "clock" => t("时钟", "Clock"),
        "countdown" => t("倒计时", "Countdown"),
        _ => "",
    }
}

impl Scene {
    pub(super) fn reschedule_widgets(&mut self) {
        let now = Instant::now();
        self.next_cards = Some(now);
        self.next_clock = self.windows().iter().any(time_card).then_some(now);
    }
    pub(super) fn tick_widgets(&mut self, now: Instant, storage: &Path, roots: &[String]) {
        if self.next_clock.is_some_and(|due| now >= due) {
            let mut done = None;
            let specs = array(&self.data["layout"]["windows"]);
            let mut seconds = false;
            for spec in specs.iter().filter(|s| time_card(s)) {
                let id = strval(spec, "id");
                let v = self.views.entry(id.to_string()).or_default();
                let key = board::tick_key(spec);
                if v.time_tick.is_some_and(|old| old > 0) && key == 0 && spec["kind"] == "countdown"
                {
                    let title = strval(spec, "title");
                    done = Some(format!(
                        "{} · {}",
                        if title.is_empty() {
                            label("countdown")
                        } else {
                            title
                        },
                        t("时间到", "Time's up")
                    ));
                }
                seconds |= (spec["kind"] == "clock" && spec["seconds"] == true)
                    || (spec["kind"] == "countdown"
                        && key > 0
                        && (spec["seconds"] == true || strval(spec, "deadline").len() > 16));
                if v.time_tick.replace(key) != Some(key) {
                    v.art = None;
                    if self
                        .visit
                        .as_ref()
                        .map_or(self.data["hidden"] != true, |visit| visit.board == id)
                    {
                        self.redraw = true;
                    }
                }
            }
            if let Some(text) = done {
                self.note(text);
            }
            let epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            let interval = if seconds { 1000 } else { 60000 };
            self.next_clock = Some(
                now + Duration::from_millis(interval - epoch.as_millis() as u64 % interval + 8),
            );
        }
        if !self.next_cards.is_some_and(|at| now >= at) {
            return;
        }
        // A moving row cannot change the target of a press or a drag.
        if self.pressed.is_some() || self.dragging || self.foreign || self.native_drag.is_some() {
            self.next_cards = Some(now + Duration::from_millis(200));
            return;
        }
        let specs = array(&self.data["layout"]["windows"]);
        let shelf = specs.iter().any(|w| w["kind"] == "shelf");
        let changed = self.stash.poll(storage, shelf);
        let updates = self.feed.poll(storage, roots, specs);
        self.next_cards = specs
            .iter()
            .any(collection)
            .then(|| now + Duration::from_millis(if shelf { 350 } else { 750 }));
        if changed || updates {
            for spec in specs {
                if ((changed && spec["kind"] == "shelf") || (updates && spec["kind"] == "activity"))
                    && let Some(v) = self.views.get_mut(strval(spec, "id"))
                {
                    v.art = None;
                    self.redraw = true;
                }
            }
            let stale: Vec<_> = self
                .selected
                .iter()
                .filter(|id| collection_key(id) && self.collection_item(id).is_none())
                .cloned()
                .collect();
            for id in stale {
                self.selected.remove(&id);
            }
            self.reindex_art();
            self.check_item_tip();
        }
        if let Some(error) = self.stash.take_error() {
            self.note(error);
        }
        if let Some(note) = self.feed.note.take() {
            self.note(note);
        }
        // Resolve legacy paths once, then follow the rule identity even
        // after a folder edit. Do not focus a card on a passive refresh.
        if self.visit.is_none() && !self.feed.bindings.is_empty() {
            let mut dirty = false;
            for (win, id, path) in std::mem::take(&mut self.feed.bindings) {
                dirty |= self.bind_activity(&win, &id, &path);
            }
            if dirty {
                self.save();
            }
        }
    }
    pub(super) fn add_widget(&mut self, kind: &str, at: (i32, i32), deadline: &str) {
        if self.visit.is_some() {
            return;
        }
        if kind == "shelf"
            && let Some(s) = self.windows().iter().find(|s| s["kind"] == kind)
        {
            let id = strval(s, "id").to_owned();
            self.raise(&id);
            self.reveal_for_key(&id);
            self.note(t(
                "桌面上已有暂存组件。",
                "The shelf is already on the desktop.",
            ));
            return;
        }
        if self
            .windows()
            .iter()
            .filter(|s| desktop_data::utility_card(s))
            .count()
            >= 24
        {
            self.note(t("请先移除一个组件。", "Remove a widget first."));
            return;
        }
        let mut spec = json!({"kind":kind,"ids":[],"title":"","opacity":board::DEFAULT_BACKGROUND_OPACITY,"autoFold":false});
        let Some((w, h, _, _)) = dimensions(&spec) else {
            return;
        };
        if kind == "countdown" {
            let Some(value) = board::parse_deadline(deadline) else {
                self.bad_deadline();
                return;
            };
            spec["seconds"] =
                json!(deadline.bytes().all(|c| c.is_ascii_digit()) || value.len() > 16);
            if let Ok(n) = deadline.parse::<u64>() {
                spec["durationMinutes"] = json!(n);
            }
            spec["deadline"] = json!(value);
        }
        let index = self
            .screens
            .iter()
            .position(|s| s.area.contains(at.0, at.1))
            .unwrap_or_default();
        let Some(&screen) = self.screens.get(index) else {
            return;
        };
        let occupied = self
            .windows()
            .iter()
            .filter_map(|s| self.full_bounds(strval(s, "id")))
            .chain(
                self.grid
                    .assigned
                    .iter()
                    .filter_map(|(_, i)| self.grid.cells.get(*i).map(|(_, r)| *r)),
            )
            .collect::<Vec<_>>();
        let pos = weather::widget_position(screen, at, &occupied, w, h);
        let id = format!("{}-{}", kind, crate::automation::unique());
        spec["id"] = json!(id);
        spec["board"] = screen.fractions(pos, index);
        let Some(list) = self.data["layout"]["windows"].as_array_mut() else {
            return;
        };
        list.push(spec);
        self.reset_folders();
        self.selected.clear();
        self.anchor = None;
        self.focus = Some(Hit::Header(id.clone()));
        self.invalidate(&id);
        self.save();
        if self.hidden() {
            self.note(t(
                "桌面已隐藏。右键选择「显示桌面图标」。",
                "The desktop is hidden. Right-click and choose Show desktop icons.",
            ));
        }
    }
    fn bad_deadline(&mut self) {
        self.note(t(
            "请输入有效日期、日期和时间，或正整数分钟。",
            "Enter a valid date, date and time, or a positive number of minutes.",
        ));
    }
    pub(super) fn set_deadline(&mut self, id: &str, at: (i32, i32), value: &str) {
        if value.is_empty() {
            return;
        }
        if id.is_empty() {
            self.add_widget("countdown", at, value);
            return;
        }
        let Some(deadline) = board::parse_deadline(value) else {
            self.bad_deadline();
            return;
        };
        if let Some(spec) = self.spec_mut(id).filter(|w| w["kind"] == "countdown") {
            spec["deadline"] = json!(deadline);
            spec["seconds"] =
                json!(value.bytes().all(|c| c.is_ascii_digit()) || deadline.len() > 16);
            if let Ok(n) = value.parse::<u64>() {
                spec["durationMinutes"] = json!(n);
            } else if let Some(o) = spec.as_object_mut() {
                o.remove("durationMinutes");
            }
            self.views.remove(id);
            self.invalidate(id);
            self.save();
        }
    }
    fn bind_activity(&mut self, win: &str, id: &str, path: &str) -> bool {
        let Some(spec) = self.spec_mut(win).filter(|s| s["kind"] == "activity") else {
            return false;
        };
        if strval(spec, "path") == path && strval(spec, "ruleId") == id {
            return false;
        }
        spec["path"] = json!(path);
        spec["ruleId"] = json!(id);
        if self.focus.as_ref().is_some_and(|h| h.window() == win) {
            self.selected.clear();
            self.anchor = None;
            self.focus = Some(Hit::Header(win.into()));
        }
        if let Some(view) = self.views.get_mut(win) {
            view.scroll = 0;
        }
        self.invalidate(win);
        true
    }
    pub(super) fn select_activity(&mut self, win: &str, rule: Option<Value>) {
        let rule = rule.unwrap_or_default();
        if self.bind_activity(win, strval(&rule, "ruleId"), strval(&rule, "folder")) {
            self.save();
        }
    }
    pub(super) fn collection_rows(&self, win: &str) -> &[Value] {
        match strval(self.spec(win), "kind") {
            "shelf" => self.stash.rows(),
            "activity" => self.feed.rows(win),
            _ => &[],
        }
    }
    pub(super) fn collection_item(&self, id: &str) -> Option<&Value> {
        if id.starts_with("stash:") {
            self.stash.rows().iter().find(|s| s["id"] == id)
        } else if id.starts_with("activity-") {
            self.windows()
                .iter()
                .filter(|w| w["kind"] == "activity")
                .flat_map(|w| self.feed.rows(strval(w, "id")))
                .find(|s| s["id"] == id)
        } else {
            None
        }
    }
    pub(super) fn collection_selection(&self) -> Option<Vec<&Value>> {
        if !self.selected.iter().any(|k| collection_key(k)) {
            return None;
        }
        let win = self.anchor.as_ref().or(self.focus.as_ref())?.window();
        Some(
            self.collection_rows(win)
                .iter()
                .filter(|v| self.selected.contains(strval(v, "id")))
                .collect(),
        )
    }
    pub(super) fn send_paths(&mut self, mut args: Value, reply: Reply) -> bool {
        if let Some(rows) = self.collection_selection() {
            if rows.len() != self.selected.len() || rows.iter().any(|row| !usable(row)) {
                self.note(t(
                    "部分项目已失效，请重新选择。",
                    "Some items are unavailable. Select again.",
                ));
                return false;
            }
            if rows
                .first()
                .is_some_and(|r| strval(r, "id").starts_with("stash:"))
            {
                let ids = rows
                    .iter()
                    .map(|r| strval(r, "id").to_owned())
                    .collect::<Vec<_>>();
                match self.stash.ticket(&ids) {
                    Ok(ticket) => args["shelf"] = ticket,
                    Err(e) => {
                        self.note(e);
                        return false;
                    }
                }
            }
        }
        self.send(args, reply)
    }
    pub(super) fn collection_action(&mut self, key: &str, kind: &str) {
        let item = self.item(key);
        if !usable(item) {
            self.note(t("此项目已不可用。", "This item is no longer available."));
            return;
        }
        let mut args = json!({"op":"run","kind":kind,"data":item["path"]});
        if key.starts_with("stash:") {
            match self.stash.ticket(&[key.into()]) {
                Ok(ticket) => args["shelf"] = ticket,
                Err(e) => {
                    self.note(e);
                    return;
                }
            }
        }
        self.send(args, Reply::Action);
    }
    pub(super) fn remove_from_shelf(&mut self) {
        let ids = self
            .selected
            .iter()
            .filter(|id| id.starts_with("stash:"))
            .cloned()
            .collect::<Vec<_>>();
        if !ids.is_empty() {
            self.stash.remove(&ids);
        }
    }
}
