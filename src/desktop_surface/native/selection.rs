//! Selection is based on the ordered logical results of the board, including
//! rows below the viewport. Never use unfiltered indices to extend a range.
use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

fn navigate(
    len: usize,
    here: Option<usize>,
    key: u16,
    shift: bool,
    viewport: i32,
    cell: impl Fn(usize) -> Rect,
) -> Option<usize> {
    let last = len.checked_sub(1)?;
    match key {
        VK_HOME => return Some(0),
        VK_END => return Some(last),
        VK_TAB => {
            return Some(match (here, shift) {
                (Some(0) | None, true) => last,
                (Some(i), true) => i - 1,
                (Some(i), false) => (i + 1) % len,
                (None, false) => 0,
            });
        }
        _ => {}
    }
    let Some(index) = here.filter(|i| *i < len) else {
        return Some(0);
    };
    let from = cell(index);
    let centre = |r: Rect| {
        (
            i64::from(r.x) + i64::from(r.w) / 2,
            i64::from(r.y) + i64::from(r.h) / 2,
        )
    };
    let (x, y) = centre(from);
    let stride = if matches!(key, VK_PRIOR | VK_NEXT) {
        i64::from((viewport - from.h).max(1))
    } else {
        0
    };
    (0..len)
        .filter_map(|n| {
            let (tx, ty) = centre(cell(n));
            let (forward, cross) = match key {
                VK_LEFT => (x - tx, ty - y),
                VK_RIGHT => (tx - x, ty - y),
                VK_DOWN | VK_NEXT => (ty - y, tx - x),
                _ => (y - ty, tx - x),
            };
            (forward > 0).then_some(((forward - stride).abs() + cross.abs() * 4, n))
        })
        .min()
        .map(|(_, i)| i)
}

impl Scene {
    fn board_order(&self, win: &str) -> Option<board::Order<'_>> {
        let view = self.views.get(win)?;
        let spec = self.spec(win);
        let groups: Vec<_> = array(&spec["ids"])
            .iter()
            .filter_map(|id| {
                let g = self.group(id.as_str()?);
                g.is_object().then_some(g)
            })
            .collect();
        let scale = self
            .screens
            .get(self.spec_screen(spec))
            .map_or(1., |s| s.scale);
        if widgets::collection(spec) {
            return Some(board::collection_order(
                self.collection_rows(win),
                &self.effective_spec(spec),
                view.bounds,
                scale,
            ));
        }
        Some(board::order(
            &groups,
            &self.effective_spec(spec),
            &view.query,
            view.bounds,
            scale,
        ))
    }
    fn filtering(&self, win: &str) -> bool {
        self.views
            .get(win)
            .is_some_and(|v| !v.query.trim().is_empty())
    }

    pub(super) fn filtered_selection(&self) -> Option<board::Order<'_>> {
        // During a drag, the destination may temporarily become active. Its
        // results must never replace the selection from the source tab.
        if self.dragging || self.native_drag.is_some() {
            return None;
        }
        let owner = self.focus.as_ref().or(self.anchor.as_ref())?.window();
        if !self.filtering(owner) {
            return None;
        }
        self.board_order(owner)
    }
    pub(super) fn reconcile_selection(&mut self) {
        if self.selected.is_empty() && self.anchor.is_none() {
            return;
        }
        let Some(order) = self.filtered_selection() else {
            return;
        };
        let allowed: HashSet<String> = order.items.iter().map(|e| e.key().to_owned()).collect();
        self.selected.retain(|key| allowed.contains(key));
        if self
            .anchor
            .as_ref()
            .is_some_and(|hit| !allowed.contains(hit.key()))
        {
            self.anchor = None;
        }
        if let Some(hit) = self
            .focus
            .as_ref()
            .filter(|hit| !hit.key().is_empty() && !allowed.contains(hit.key()))
        {
            self.focus = Some(Hit::Body(hit.window().to_owned()));
        }
    }
    pub(super) fn reset_query_selection(&mut self, win: &str) {
        if let Some(view) = self.views.get_mut(win) {
            view.scroll = 0;
            view.surrogate = None;
        }
        self.anchor = None;
        self.focus = Some(Hit::Body(win.to_owned()));
        if self.selected.is_empty() {
            self.invalidate(win);
        } else {
            self.selected.clear();
            self.invalidate_all();
        }
    }

    pub(super) fn query_unit(&mut self, unit: usize) {
        let Some(focus) = self.focus.as_ref() else {
            return;
        };
        let win = focus.window().to_owned();
        let Some(view) = self.views.get_mut(&win).filter(|v| !v.query.is_empty()) else {
            return;
        };
        let Ok(unit) = u16::try_from(unit) else {
            return;
        };
        if (0xd800..=0xdbff).contains(&unit) {
            view.surrogate = Some(unit);
            return;
        }
        let high = view.surrogate.take();
        let ch = match unit {
            0xdc00..=0xdfff => high.and_then(|hi| char::decode_utf16([hi, unit]).next()?.ok()),
            _ => char::from_u32(unit.into()),
        };
        if let Some(ch) = ch.filter(|c| !c.is_control() && view.query.len() + c.len_utf8() <= 512) {
            view.query.push(ch);
            self.reset_query_selection(&win);
        }
    }

    pub(super) fn visible_items<'a>(&'a self, win: &str, group: &str) -> Vec<&'a Value> {
        if widgets::collection(self.spec(win)) {
            return self.collection_rows(win).iter().collect();
        }
        if self.filtering(win) {
            return self
                .board_order(win)
                .into_iter()
                .flat_map(|o| o.items)
                .map(|e| e.item)
                .collect();
        }
        array(&self.group(group)["items"]).iter().collect()
    }

    pub(super) fn desktop_page(&mut self, requested: usize) {
        let page = requested.min(self.grid.pages.saturating_sub(1));
        if page == self.page || self.dragging || self.native_drag.is_some() {
            return;
        }
        self.page = page;
        // The range anchor and keyboard target belong to the previous grid.
        // Clearing just the highlight can leave a hidden, actionable range.
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
        self.invalidate_all();
    }

    pub(super) fn select_all(&mut self, win: &str, group: &str) {
        if self.filtering(win) || widgets::collection(self.spec(win)) {
            let Some(order) = self.board_order(win) else {
                return;
            };
            let first = order.items.first().map(|e| e.hit(win));
            self.selected = order.items.iter().map(|e| e.key().to_owned()).collect();
            self.anchor = first.clone();
            self.focus = Some(first.unwrap_or_else(|| Hit::Body(win.to_owned())));
        } else {
            let items = array(&self.group(group)["items"]);
            let first = items
                .first()
                .map(|v| Hit::Item(win.into(), group.into(), strval(v, "id").into()));
            self.selected = items
                .iter()
                .map(|v| strval(v, "id"))
                .filter(|s| !s.is_empty() && *s != BIN)
                .map(str::to_owned)
                .collect();
            self.anchor = first;
        }
        self.invalidate_all();
    }

    pub(super) fn select(&mut self, h: Hit, flags: usize) {
        let key = h.key();
        if key.is_empty() {
            return;
        }
        let ctrl = flags & CTRL != 0;
        let search = self.filtering(h.window());
        let anchor = self
            .anchor
            .as_ref()
            .filter(|a| a.window() == h.window() && (search || a.group() == h.group()));
        let mut range = None;
        if search || (flags & SHIFT != 0 && anchor.is_some()) {
            let rows = self.visible_items(h.window(), h.group());
            let pos = |v: &Hit| rows.iter().position(|i| strval(i, "id") == v.key());
            let Some(to) = pos(&h) else {
                return;
            };
            if flags & SHIFT != 0
                && let Some(from) = anchor.and_then(pos)
            {
                range = Some(
                    rows[from.min(to)..=from.max(to)]
                        .iter()
                        .map(|v| strval(v, "id").to_owned())
                        .collect::<Vec<_>>(),
                );
            }
        }
        if !ctrl || anchor.is_none() {
            self.selected.clear();
        }
        if let Some(add) = range {
            self.selected.extend(add);
        } else {
            if !ctrl || !self.selected.remove(key) {
                self.selected.insert(key.into());
            }
            self.anchor = Some(h.clone());
        }
        self.focus = Some(h);
        self.invalidate_all();
    }

    pub(super) fn navigate_item(&mut self, win: &str, k: u16, flags: usize) {
        let shift = flags & SHIFT != 0;
        let target = if win.is_empty() {
            let cells: Vec<_> = self
                .hits
                .iter()
                .filter(|(_, h)| h.window().is_empty() && !h.key().is_empty())
                .collect();
            let here = cells
                .iter()
                .position(|(_, h)| Some(h) == self.focus.as_ref());
            navigate(cells.len(), here, k, shift, 0, |n| cells[n].0).map(|n| cells[n].1.clone())
        } else {
            let Some(order) = self.board_order(win) else {
                return;
            };
            let here = self.focus.as_ref().and_then(|focus| {
                order
                    .items
                    .iter()
                    .position(|i| i.group == focus.group() && i.key() == focus.key())
            });
            let Some(index) = navigate(order.items.len(), here, k, shift, order.viewport, |n| {
                order.items[n].rect
            }) else {
                return;
            };
            let item = &order.items[index];
            let hit = item.hit(win);
            let rect = item.rect;
            let viewport = order.viewport;
            let limit = order.limit;
            if let Some(view) = self.views.get_mut(win) {
                let step = (viewport - rect.h).max(1);
                view.scroll = match k {
                    VK_HOME => 0,
                    VK_END => limit,
                    VK_PRIOR => view.scroll.saturating_sub(step).max(0),
                    VK_NEXT => view.scroll.saturating_add(step).min(limit),
                    _ => view.scroll,
                };
                if rect.y < view.scroll {
                    view.scroll = rect.y.max(0);
                } else if rect.y + rect.h > view.scroll + viewport {
                    view.scroll = (rect.y + rect.h - viewport).clamp(0, limit);
                }
            }
            Some(hit)
        };
        if let Some(hit) = target {
            // Shift reverses Tab. Only range navigation extends the current selection.
            self.select(hit, if k == VK_TAB { 0 } else { flags });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Scene, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::sync_channel(8);
        let mut scene = Scene::new(tx, true, 0, None);
        let _ = rx.try_recv();
        scene.data = json!({"groups":[
          {"id":"b","title":"Beta","items":[
            {"id":"b1","name":"hit B","path":"B1"},{"id":"b2","name":"other","path":"B2"}]},
          {"id":"a","title":"Alpha","items":[
            {"id":"a1","name":"hit A1","path":"A1"},{"id":"a2","name":"other","path":"A2"},{"id":"a3","name":"hit A3","path":"A3"}]}],
          "layout":{"windows":[{"id":"w","ids":["a","b"],"selectedGroupId":"a","view":"list"}]}});
        scene.views.insert(
            "w".into(),
            View {
                query: " hit".into(),
                bounds: Rect {
                    x: 0,
                    y: 0,
                    w: 550,
                    h: 180,
                },
                ..Default::default()
            },
        );
        scene.focus = Some(Hit::Body("w".into()));
        (scene, rx)
    }

    #[test]
    fn hover_does_not_follow_a_late_reply_or_navigate_the_mapped_tab() {
        let (mut scene, rx) = sample();
        scene.loading = false;
        scene.data["groups"][1]["root"] = json!(r"D:\Work");
        scene.data["groups"][1]["items"][0]["path"] = json!(r"D:\Work\notes");
        scene.data["groups"][1]["items"][0]["isDir"] = true.into();
        let screen = Rect {
            x: 0,
            y: 0,
            w: 950,
            h: 700,
        };
        scene.screens = vec![Monitor {
            area: screen,
            scale: 1.25,
        }];
        let source = Hit::Item("w".into(), "a".into(), "a1".into());
        scene.hits.push((
            Rect {
                x: 65,
                y: 72,
                w: 80,
                h: 88,
            },
            source.clone(),
        ));
        let original = scene.data.clone();
        scene.point_folder(Some(&source));
        scene.tick_folders(Instant::now() + Duration::from_secs(1));
        assert_eq!(scene.cascade.len(), 1);
        let queued = rx.try_recv().unwrap();
        assert_eq!(queued["op"], "hoverFolder");
        scene.input(WM_KEYDOWN, 0, VK_ESCAPE as isize, 0);
        scene.receive(json!({"id":queued["id_"],"data":{"items":[{"name":"late"}]}}));
        assert_eq!(scene.cascade.len(), 0);
        assert_eq!(scene.data, original);
        scene.data["layout"]["windows"][0]["expandFolders"] = false.into();
        scene.point_folder(Some(&source));
        scene.tick_folders(Instant::now() + Duration::from_secs(1));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn pinned_pages_do_not_accept_implicit_edits_or_surprise_a_drag() {
        let (mut scene, rx) = sample();
        scene.loading = false;
        scene.data["groups"][1]["kind"] = "search".into();
        scene.views.get_mut("w").unwrap().query.clear();
        scene.select(Hit::Item("w".into(), "a".into(), "a1".into()), 0);
        for (key, mods) in [
            (VK_DELETE, 0),
            (VK_F2, 0),
            (VK_X, CTRL),
            (VK_V, CTRL),
            (VK_N, CTRL | SHIFT),
        ] {
            scene.input(WM_KEYDOWN, mods, key as isize, 0);
            assert!(rx.try_recv().is_err());
        }
        scene.incoming.insert(
            "a".into(),
            searches::Page {
                id: "a".into(),
                rows: vec![],
                offset: 0,
                more: false,
                message: String::new(),
            },
        );
        scene.dragging = true;
        scene.apply_search_pages();
        assert_eq!(scene.list_paths(), ["A1"]);
        scene.dragging = false;
        scene.apply_search_pages();
        assert!(scene.selected.is_empty() && scene.anchor.is_none());
    }
    #[test]
    fn page_change_drops_old_range_and_keyboard_target_only_on_a_real_turn() {
        let (mut scene, rx) = sample();
        scene.grid.pages = 2;
        let item = |id: &str| Hit::Item(String::new(), "a".into(), id.into());
        scene.select(item("a1"), 0);
        scene.input(WM_KEYDOWN, 0, VK_PRIOR as isize, 0);
        assert_eq!(scene.list_paths(), ["A1"]);
        for key in [VK_NEXT, VK_PRIOR] {
            scene.input(WM_KEYDOWN, 0, key as isize, 0);
            assert!(scene.selected.is_empty() && scene.anchor.is_none() && scene.focus.is_none());
            scene.input(WM_KEYDOWN, 0, VK_SPACE as isize, 0);
            scene.input(WM_KEYDOWN, 0, VK_RETURN as isize, 0);
            assert!(rx.try_recv().is_err());
            scene.select(item("a3"), SHIFT);
            assert_eq!(scene.list_paths(), ["A3"]);
            scene.select(item("a2"), SHIFT);
            assert_eq!(scene.list_paths(), ["A2", "A3"]);
        }
    }
    #[test]
    fn filtered_drag_keeps_selected_search_references_at_their_source() {
        let (mut scene, _) = sample();
        scene.data["groups"][0]["kind"] = "search".into();
        let plain = Hit::Item("w".into(), "a".into(), "a1".into());
        scene.select(plain.clone(), 0);
        assert!(!scene.reference_drag(&plain));
        scene.select(Hit::Item("w".into(), "b".into(), "b1".into()), CTRL);
        assert!(scene.reference_drag(&plain));
    }
    #[test]
    fn filtered_range_select_all_preview_and_file_operations_agree() {
        let (mut scene, rx) = sample();
        scene.select(Hit::Item("w".into(), "a".into(), "a1".into()), 0);
        scene.select(Hit::Item("w".into(), "a".into(), "a3".into()), SHIFT);
        assert_eq!(scene.list_paths(), ["A1", "A3"]);
        scene.select(Hit::Item("w".into(), "b".into(), "b1".into()), SHIFT);
        assert_eq!(scene.list_paths(), ["A1", "A3", "B1"]);
        scene.input(WM_KEYDOWN, CTRL, VK_A as isize, 0);
        assert_eq!(scene.list_paths(), ["A1", "A3", "B1"]);
        assert_eq!(scene.selected.len(), 3);
        // Observe the internal request without ever dispatching a file operation.
        scene.input(WM_KEYDOWN, 0, VK_SPACE as isize, 0);
        let request = rx.try_recv().expect("preview request");
        assert_eq!(request["op"], "preview");
        let ids = array(&request["items"])
            .iter()
            .map(|v| strval(v, "id"))
            .collect::<Vec<_>>();
        assert_eq!(ids, ["a1", "a3", "b1"]);
        assert_eq!(request["index"], 0);
        assert!(rx.try_recv().is_err());
    }
    #[test]
    fn space_reuses_one_live_preview_and_launches_again_after_close() {
        let (mut scene, rx) = sample();
        scene.select(Hit::Item("w".into(), "a".into(), "a1".into()), 0);
        scene.input(WM_KEYDOWN, 0, VK_SPACE as isize, 0);
        let first = rx.try_recv().expect("first preview");
        assert_eq!(first["op"], "preview");
        assert_eq!(first["source"]["surface"], 0);
        scene.input(WM_KEYDOWN, 0, VK_SPACE as isize, 0);
        let update = rx.try_recv().unwrap();
        assert_eq!(update["op"], "previewSelection");
        assert_eq!(update["items"], first["items"]);
        assert!(rx.try_recv().is_err(), "a second preview was launched");
        scene.receive(json!({"id":first["id_"],"ok":true,"result":null}));
        scene.input(WM_KEYDOWN, 0, VK_SPACE as isize, 0);
        let again = rx.try_recv().expect("new preview after the old one closed");
        assert_eq!(again["op"], "preview");
        assert_ne!(first["id_"], again["id_"]);
        assert_eq!(scene.list_paths(), ["A1"]);
    }
    #[test]
    fn changed_results_cannot_leak_an_old_selection() {
        let (mut scene, _) = sample();
        scene.select_all("w", "a");
        scene.selected.insert("a2".into());
        assert_eq!(scene.list_paths(), ["A1", "A3", "B1"]);
        scene.data["groups"][1]["items"][0]["name"] = "no longer a match".into();
        scene.reconcile_selection();
        assert_eq!(scene.list_paths(), ["A3", "B1"]);
        assert_eq!(scene.selected.len(), 2);
        assert!(scene.anchor.is_none());
        scene.input(WM_CHAR, 0, 'x' as isize, 0);
        assert!(scene.selected.is_empty() && scene.list_paths().is_empty());
        scene.input(WM_KEYDOWN, CTRL, VK_A as isize, 0);
        assert!(scene.selected.is_empty());
    }
    #[test]
    fn keyboard_reaches_offscreen_entries_and_reverse_tab_does_not_extend() {
        let (mut scene, _) = sample();
        scene.input(WM_KEYDOWN, 0, VK_END as isize, 0);
        assert_eq!(scene.list_paths(), ["B1"]);
        assert!(scene.views["w"].scroll > 0);
        scene.input(WM_KEYDOWN, 0, VK_HOME as isize, 0);
        assert_eq!(scene.views["w"].scroll, 0);
        scene.input(WM_KEYDOWN, SHIFT, VK_TAB as isize, 0);
        assert_eq!(scene.list_paths(), ["B1"]);
        scene.input(WM_KEYDOWN, 0, VK_TAB as isize, 0);
        assert_eq!(scene.list_paths(), ["A1"]);
        assert!(navigate(0, None, VK_END, false, 0, |_| unreachable!()).is_none());
    }
    #[test]
    fn surrogate_input_and_grapheme_backspace_leave_no_partially_deleted_query() {
        let (mut scene, _) = sample();
        for c in "👩‍💻".encode_utf16() {
            scene.input(WM_CHAR, 0, c as isize, 0);
        }
        assert_eq!(scene.views["w"].query, " hit👩‍💻");
        scene.input(WM_KEYDOWN, 0, VK_BACK as isize, 0);
        assert_eq!(scene.views["w"].query, " hit");
        scene.input(WM_CHAR, 0, 0xd83d, 0);
        scene.input(WM_KEYDOWN, 0, VK_ESCAPE as isize, 0);
        assert_eq!(scene.views["w"].query, "");
        assert!(scene.views["w"].surrogate.is_none());
    }
}
