use super::*;
impl Scene {
    pub(super) fn pin(&self, id: &str) -> bool {
        self.group(id)["kind"] == "search"
    }
    pub(super) fn turn_search(&mut self, win: &str, next: bool) {
        let id = self.active(win);
        let group = self.group(id);
        let offset = group["offset"].as_u64().unwrap_or(0) as usize;
        if !self.pin(id)
            || (next && (group["more"] != true || offset >= 10_000_000))
            || (!next && offset == 0)
        {
            return;
        }
        let offset = if next {
            offset + desktop_data::MAX_RESULTS
        } else {
            offset.saturating_sub(desktop_data::MAX_RESULTS)
        };
        if self
            .tx
            .try_send(json!({"op":"turnSearch","group":id,"offset":offset}))
            .is_err()
        {
            self.note(t(
                "文件操作较多，请稍后重试。",
                "Too many file operations. Try again shortly.",
            ));
        } else {
            self.reset_folders();
        }
    }
    pub(super) fn keep_search_pages(&mut self, state: &mut Value) {
        // A change in another folder must not clear a live search page.
        for group in state["groups"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter(|g| g["kind"] == "search")
        {
            if let Some(old) = self
                .data
                .get_mut("groups")
                .and_then(Value::as_array_mut)
                .and_then(|groups| groups.iter_mut().find(|g| g["id"] == group["id"]))
                && old["search"] == group["search"]
                && old["loaded"] == true
            {
                // The old list is being retired by adopt(). Move, don't
                // clone, up to 500 entries for every unchanged pin.
                for k in ["items", "more", "loaded", "error", "offset"] {
                    group[k] = old[k].take()
                }
            }
        }
    }
    pub(super) fn apply_search_pages(&mut self) {
        if self.incoming.is_empty()
            || self.loading
            || self.foreign
            || self.dragging
            || self.pressed.is_some()
            || self.native_drag.is_some()
        {
            return;
        }
        let mut changed = false;
        for (id, page) in std::mem::take(&mut self.incoming) {
            let Some(group) = self.data["groups"].as_array_mut().and_then(|rows| {
                rows.iter_mut()
                    .find(|g| g["id"] == id && g["kind"] == "search")
            }) else {
                continue;
            };
            let turned = group["offset"].as_u64().unwrap_or(0) != page.offset as u64;
            group["offset"] = page.offset.into();
            group["items"] = Value::Array(page.rows);
            group["more"] = page.more.into();
            group["error"] = page.message.into();
            group["loaded"] = true.into();
            if turned
                && let Some(owner) = self
                    .windows()
                    .iter()
                    .find(|s| s["selectedGroupId"] == id)
                    .map(|s| strval(s, "id").to_owned())
            {
                if let Some(v) = self.views.get_mut(&owner) {
                    v.scroll = 0;
                    v.query.clear()
                }
                if self.focus.as_ref().is_some_and(|h| h.window() == owner) {
                    self.selected.clear();
                    self.anchor = None;
                    self.focus = Some(Hit::Body(owner))
                }
            }
            changed = true;
        }
        if !changed {
            return;
        }
        self.check_item_tip();
        let valid: HashSet<&str> = array(&self.data["groups"])
            .iter()
            .flat_map(|g| array(&g["items"]))
            .map(|v| strval(v, "id"))
            .collect();
        self.selected
            .retain(|k| k == BIN || valid.contains(k.as_str()));
        if self
            .focus
            .as_ref()
            .is_some_and(|h| !h.key().is_empty() && h.key() != BIN && !valid.contains(h.key()))
        {
            self.focus = self
                .focus
                .as_ref()
                .map(|h| Hit::Body(h.window().to_owned()));
            self.anchor = None;
        }
        self.reconcile_selection();
        self.reindex_art();
        self.invalidate_all();
    }
}
