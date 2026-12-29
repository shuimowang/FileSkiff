//! Shared, cancellable index queries for the workspace and modal picker.
//! Picker constraints travel with every page, count and live refresh.
use super::super::{Mode, Row};
use super::{Browser, LIMIT, Page};
use crate::i18n::t;
use gpui::{Context, Focusable, KeyDownEvent, Window};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

type Catalog = Arc<OnceLock<crate::index::IndexService>>;
fn search_rows(data: &Value, picker: Option<&crate::picker::Picker>) -> Vec<Row> {
    data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Row::from_index)
        .filter(|row| row.dir || picker.is_none_or(|p| p.matches(&row.name)))
        .collect()
}
fn run(
    index: &Catalog,
    roots: &[String],
    query: &Value,
    cancel: &Arc<AtomicBool>,
) -> Result<Value, String> {
    if cancel.load(Ordering::Acquire) {
        return Err(String::new());
    }
    index
        .get_or_init(|| {
            crate::index::IndexService::new(
                crate::index_database(roots),
                roots.iter().map(PathBuf::from).collect(),
                crate::get_profile(),
            )
        })
        .request_while(query, Some(cancel.clone()))
}

impl Browser {
    pub(in super::super) fn query_edited(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.mode == Mode::Browse {
            // Do not discard a restored page or pending selection on a
            // duplicate notification, including after IME composition.
            let term = self.filter.read(cx).value().trim().to_owned();
            if self
                .search
                .last
                .as_ref()
                .is_some_and(|(text, query)| *text == term && *query == self.search.snapshot(cx))
            {
                return;
            }
            self.session.reveal.clear();
            self.restore_position = None;
        }
        self.search.change = Default::default();
        self.search.query.offset = 0;
        self.reload(w, cx);
    }
    pub(in super::super) fn load_index_page(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        ticket: u64,
    ) {
        let text = self.filter.read(cx).value().trim().to_owned();
        let filters = self.search.snapshot(cx);
        let editing = self
            .search
            .last
            .as_ref()
            .is_none_or(|(old, _)| *old != text);
        let hidden = self.session.show_hidden;
        let mut status = json!({"action":"status"});
        filters.scope.apply(&mut status, &self.session.path);
        let mut query = match filters.request(&text, &self.session.path, hidden) {
            Ok(Some(mut v)) => {
                v["showProtected"] = json!(hidden && self.session.options.protected);
                // Publish the first page before asking SQLite for a large count.
                v["includeCount"] = false.into();
                v
            }
            Ok(None) => status.clone(),
            Err(err) => {
                self.busy = false;
                self.search.page = Page::default();
                self.search.last = None;
                self.error = err;
                self.rows.clear();
                cx.notify();
                return;
            }
        };
        let active = query.get("query").is_some();
        let picker = self.session.picker.clone();
        if let Some(p) = picker.as_ref() {
            // Opening the picker on Search does not need an index worker
            // until there is something to look up.
            if !active {
                self.busy = false;
                self.search.page = Page::default();
                self.search.last = None;
                self.rows.clear();
                cx.notify();
                return;
            }
            p.restrict_index(&mut query);
        }
        let offset = filters.offset;
        self.search.last = Some((text, filters));
        self.search.page.active = active;
        let cancel = Arc::new(AtomicBool::new(false));
        self.search.cancelled = Some(cancel.clone());
        let roots = Arc::new(self.session.roots.clone());
        let index = self.index.clone();
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let request = |q: Value| {
                let (index, cancel, roots) = (index.clone(), cancel.clone(), roots.clone());
                async move { run(&index, &roots, &q, &cancel) }
            };
            if editing && active {
                cx.background_executor()
                    .timer(Duration::from_millis(105))
                    .await;
            }
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let start = Instant::now();
            let mut result = cx.background_executor().spawn(request(query.clone())).await;
            for delay in [120, 240, 480, 960, 1500] {
                if !result.as_ref().is_ok_and(|v| v["readerError"].is_string()) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                result = cx.background_executor().spawn(request(query.clone())).await;
            }
            if let Some(error) = result.as_ref().ok().and_then(|v| v["readerError"].as_str()) {
                result = Err(error.to_owned());
            }
            if result
                .as_ref()
                .is_ok_and(|v| v["canSuggest"] == true && v["building"] != true)
            {
                // Fuzzy candidate scoring is reserved for a settled empty
                // literal result. The backend rechecks exact hits atomically.
                cx.background_executor()
                    .timer(Duration::from_millis(210))
                    .await;
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                query["fuzzyFallback"] = true.into();
                result = cx.background_executor().spawn(request(query.clone())).await;
            }
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let elapsed = start.elapsed().as_millis();
            let mut page = Page::default();
            let rows = result.map(|v| {
                page = Page::read(&v);
                page.active = active;
                search_rows(&v, picker.as_deref())
            });
            let need_count = active
                && rows
                    .as_ref()
                    .is_ok_and(|items| page.more || (items.is_empty() && offset > 0));
            if !need_count && active {
                page.count = rows
                    .as_ref()
                    .ok()
                    .map(|items| (offset + items.len()) as u64);
            }
            let mut building = page.building;
            let mut version = page.version;
            let mut indexed = page.count_indexed;
            let mut preparing = page.preparing;
            let failed = rows.is_err();
            let _ = this.update_in(cx, |s, w, cx| {
                if s.generation != ticket {
                    return;
                }
                s.busy = false;
                s.search.page = page;
                s.search.started_ms = elapsed;
                s.rows = rows.unwrap_or_else(|e| {
                    s.error = e;
                    vec![]
                });
                s.refilter(w, cx);
                let reveal = std::mem::take(&mut s.session.reveal);
                let restore = s.restore_position.take();
                if !failed && restore.is_some() {
                    s.search.change.record(&reveal, &s.rows);
                }
                s.restore_selection(reveal, restore);
                if let Some(pos) = s.focus_only.or(s.cursor) {
                    s.scroll
                        .scroll_to_item(pos / s.columns(), super::super::ScrollStrategy::Nearest);
                }
                if !s.typed && !s.selected.is_empty() {
                    s.sync_picker_name(w, cx);
                }
                s.select_search_head(w, cx);
                cx.notify();
            });
            if failed || cancel.load(Ordering::Acquire) {
                return;
            }
            // Subsequent updates are off-screen reads. Keep a separate copy of
            // the full page request, independent of the cheap count query.
            let mut update_query = query.clone();
            update_query["includeCount"] = true.into();
            update_query["fuzzyFallback"] = true.into();
            if need_count {
                cx.background_executor()
                    .timer(Duration::from_millis(95))
                    .await;
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                query["includeCount"] = true.into();
                query["limit"] = 1.into();
                query["offset"] = 0.into();
                query["order"] = Value::Null;
                if let Ok(value) = cx.background_executor().spawn(request(query)).await
                    && let Some(total) = value["count"].as_u64()
                {
                    let _ = this.update_in(cx, |s, w, cx| {
                        if s.generation != ticket {
                            return;
                        }
                        if offset > 0 && offset as u64 >= total {
                            s.search.query.offset =
                                (total.saturating_sub(1) as usize / LIMIT) * LIMIT;
                            s.reload(w, cx);
                            return;
                        }
                        s.search.page.count = Some(total);
                        cx.notify();
                    });
                }
            }
            // A status request takes only the state mutex. Refresh results
            // when coverage actually advances, never while a drag or a
            // preview owns the current selection. No fixed startup deadline.
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(if building { 760 } else { 2400 }))
                    .await;
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let Ok(ready) = this.read_with(cx, |s, _| s.ready_for_refresh()) else {
                    return;
                };
                if !ready {
                    continue;
                }
                let Ok(state) = cx
                    .background_executor()
                    .spawn(request(status.clone()))
                    .await
                else {
                    return;
                };
                let next = Page::read(&state);
                if !preparing
                    && next.building == building
                    && version == next.version
                    && indexed == next.count_indexed
                {
                    // A retry or a journal check may change only the omissions.
                    // Do not rerun the user's query or disturb the selection.
                    let _ = this.update_in(cx, |s, _, cx| {
                        let page = &mut s.search.page;
                        if s.generation == ticket && page.update_diagnostics(next) {
                            cx.notify();
                        }
                    });
                    continue;
                }
                let refresh_start = Instant::now();
                let data = if active {
                    let mut request_data = update_query.clone();
                    // A partial build can contain no literal matches yet.
                    request_data["fuzzyFallback"] = (!next.building).into();
                    let Ok(data) = cx.background_executor().spawn(request(request_data)).await
                    else {
                        continue;
                    };
                    if data["readerError"].is_string() {
                        continue;
                    }
                    data
                } else {
                    state
                };
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let mut page = Page::read(&data);
                page.active = active;
                let rows = search_rows(&data, picker.as_deref());
                let elapsed = refresh_start.elapsed().as_millis();
                let done = this
                    .update_in(cx, |s, w, cx| {
                        if s.generation != ticket {
                            return true;
                        }
                        if !s.ready_for_refresh() {
                            return false;
                        }
                        if offset > 0 && page.count.is_some_and(|total| offset as u64 >= total) {
                            s.search.change.record(&s.operation_paths(), &[]);
                            s.search.query.offset =
                                (page.count.unwrap_or_default().saturating_sub(1) as usize / LIMIT)
                                    * LIMIT;
                            s.reload(w, cx);
                            return true;
                        }
                        building = page.building;
                        version = page.version;
                        indexed = page.count_indexed;
                        preparing = page.preparing;
                        // Never blank or steal focus from a live result list while
                        // unrelated files change. Reapply just the current selection
                        // (not an obsolete snapshot from when the query started).
                        if active && rows != s.rows {
                            let current = s.visit(cx);
                            s.search.change.record(&current.selection, &rows);
                            s.rows = rows;
                            s.refilter(w, cx);
                            s.restore_selection(current.selection, Some(current.position));
                            if !s.typed && !s.selected.is_empty() {
                                s.sync_picker_name(w, cx);
                            }
                            s.search.started_ms = elapsed;
                        }
                        s.search.page = page;
                        s.select_search_head(w, cx);
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if done {
                    return;
                }
            }
        })
        .detach();
    }
    fn select_search_head(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.search.select_first && (!self.shown.is_empty() || !self.search.page.building) {
            self.search.select_first = false;
            let locate = std::mem::take(&mut self.search.locate_first);
            if self.visible
                && !self.shown.is_empty()
                && self.filter.read(cx).focus_handle(cx).is_focused(w)
            {
                self.select(0, false, false, w, cx);
                match locate {
                    Some(true) => self.locate_new_tab(cx),
                    Some(false) => self.locate_result(w, cx),
                    None => {}
                }
            }
        }
    }
    pub(in super::super) fn locate_result(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.at().map(|r| r.path.clone()) else {
            return;
        };
        if let Some(parent) = Path::new(&path).parent() {
            self.go_and_select(parent.to_string_lossy().into_owned(), Some(path), w, cx);
        }
    }
    pub(in super::super) fn search_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if self.session.mode == Mode::Browse
            && m.control
            && m.shift
            && !m.alt
            && !m.platform
            && key.eq_ignore_ascii_case("p")
        {
            if !e.is_held {
                self.pin_to_desktop(cx)
            }
            return true;
        }
        if m.alt && matches!(key, "pageup" | "pagedown") {
            let next = key == "pagedown";
            if !self.busy
                && ((next && self.search.page.more) || (!next && self.search.query.offset > 0))
            {
                self.filter_click(9, usize::from(next), w, cx);
            }
        } else if m.control && key == "enter" {
            if self.review_search_change(cx) {
                return true;
            }
            if (self.busy || (self.shown.is_empty() && self.search.page.building))
                && self.filter.read(cx).focus_handle(cx).is_focused(w)
            {
                self.search.select_first = true;
                self.search.locate_first = Some(m.shift && self.session.mode == Mode::Browse);
                return true;
            }
            if self.cursor.is_none() && !self.shown.is_empty() {
                self.select(0, false, false, w, cx);
            }
            if self.selected.len() == 1 && !self.busy && !e.is_held {
                if m.shift && self.session.mode == Mode::Browse {
                    self.locate_new_tab(cx)
                } else {
                    self.locate_result(w, cx)
                }
            }
        } else if key == "down" && self.filter.read(cx).focus_handle(cx).is_focused(w) && self.busy
        {
            self.search.select_first = true;
            self.search.locate_first = None;
        } else {
            return false;
        }
        true
    }
    pub(in super::super) fn search_empty_label(&self) -> &'static str {
        if !self.search.page.active && matches!(self.search.query.scope, super::Scope::Drives(_)) {
            t(
                "已限定磁盘，输入文件名或再选一个条件",
                "Drives selected. Enter a file name or add another filter.",
            )
        } else if !self.search.page.active {
            t(
                "输入文件名，或选择筛选条件",
                "Enter a file name or choose a filter",
            )
        } else if self.search.page.preparing {
            t("正在准备拼音索引", "Preparing the pinyin index")
        } else if self.search.page.building {
            t(
                "索引更新中，找到匹配项后会自动显示。",
                "Indexing. Matches will appear automatically.",
            )
        } else if let Some(reason) = self.search.page.coverage.scope_note() {
            reason
        } else if !self.search.page.covered {
            t(
                "当前目录不在索引范围内。",
                "This folder is outside the index.",
            )
        } else if self.search.page.coverage.skipped(&self.search.query.scope) > 0 {
            t("已索引的项目中没有匹配项", "No matches in indexed items")
        } else {
            t("没有符合条件的项目", "No matching items")
        }
    }
}
