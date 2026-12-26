// Native navigation endpoints. Included by workspace.rs to share private pane
// state without creating a second model of open folders or selected files.
use crate::automation::{self as cli, Incoming};
use std::collections::VecDeque;

struct Bridge {
    hwnd: isize,
    publish: Publisher,
    queue: VecDeque<Incoming>,
    pending: Option<Navigation>,
    scheduled: bool,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        cli::unregister(self.hwnd);
    }
}

struct Publication {
    snapshot: Value,
    response: Option<Value>,
}

// The section mutex can be held briefly by a client. Do not wait for it or
// write a large CLI response on the GPUI thread. Coalesce ordinary updates
// at the sender, but never replace a snapshot with an outstanding command.
#[derive(Default)]
struct Outbox(std::sync::Mutex<VecDeque<Publication>>);
impl Outbox {
    fn push(&self, event: Publication) {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if queue.back().is_some_and(|last| last.response.is_none()) {
            queue.pop_back();
        }
        queue.push_back(event);
    }
    fn pop(&self) -> Option<Publication> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
    }
}
struct Publisher {
    outbox: Arc<Outbox>,
    wake: std::sync::mpsc::SyncSender<()>,
}
impl Publisher {
    fn send(&self, event: Publication) {
        self.outbox.push(event);
        let _ = self.wake.try_send(());
    }
}
fn publisher(hwnd: isize, host: Arc<cli::Host>) -> Publisher {
    let (wake, rx) = std::sync::mpsc::sync_channel::<()>(1);
    let outbox = Arc::new(Outbox::default());
    let queue = outbox.clone();
    std::thread::Builder::new()
        .name("fileskiff-window-context".into())
        .spawn(move || {
            let context = crate::window_context::Context::new(hwnd);
            let mut published = Value::Null;
            while rx.recv().is_ok() {
                while let Some(mut event) = queue.pop() {
                    fit_snapshot(&mut event.snapshot);
                    let current = event.snapshot == published
                        || context.update(Some(&event.snapshot)).is_ok();
                    if let Some(mut reply) = event.response.take() {
                        if reply["ok"] == true {
                            let token = reply["token"].take();
                            if !current {
                                reply = nav_error(
                                    "not_ready",
                                    "Could not publish the current window state.",
                                    false,
                                );
                            } else if incomplete_selection(&event.snapshot, &reply) {
                                reply = nav_error(
                                    "too_large",
                                    "Selection exceeds the shared snapshot limit.",
                                    false,
                                );
                            } else {
                                reply
                                    .as_object_mut()
                                    .unwrap()
                                    .extend(event.snapshot.as_object().unwrap().clone());
                            }
                            reply["token"] = token;
                        }
                        host.finish(reply);
                    }
                    published = if current { event.snapshot } else { Value::Null };
                }
            }
        })
        .expect("native window publisher");
    Publisher { outbox, wake }
}
fn incomplete_selection(snapshot: &Value, reply: &Value) -> bool {
    reply["results"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| {
            let tab = snapshot["tabs"]
                .as_array()
                .and_then(|tabs| tabs.iter().find(|t| t["id"] == row["tabId"]));
            tab.is_some_and(|tab| {
                tab["panes"][row["pane"].as_str().unwrap_or("left")]["truncated"] == true
            })
        })
    })
}
fn nav_error(code: &str, message: &str, safe: bool) -> Value {
    json!({"ok":false,"error":code,"message":message,"safeToRetry":safe})
}

fn tab_key(id: usize) -> String {
    format!("tab-{id}")
}
fn side_name(right: bool) -> &'static str {
    if right { "right" } else { "left" }
}
fn tab_right(t: &Tab) -> bool {
    t.split && t.use_right && t.right.is_some()
}
fn tab_pane(t: &Tab, right: bool) -> Option<&Pane> {
    if right {
        t.right.as_ref().filter(|_| t.split)
    } else {
        Some(&t.left)
    }
}

fn browser_view(b: &Browser) -> &'static str {
    match b.source.as_str() {
        "" => "directory",
        "search" => "search",
        "bin" => "recycleBin",
        "recent" => "recent",
        "shelf" => "shelf",
        "tabs" => "tabs",
        _ => "virtual",
    }
}

fn pane_snapshot(b: &Browser, include_selection: bool) -> Value {
    let view = browser_view(b);
    let direct = matches!(view, "directory" | "search");
    let selection_count = if view == "recycleBin" {
        0
    } else {
        b.selected.len()
    };
    let mut result = json!({
        "path":direct.then_some(&b.session.path),
        "ready":direct && !b.deferred && !b.busy && !b.address.checking() && b.error.is_empty(),
        "view":view,"selectionCount":selection_count,"truncated":false
    });
    if b.address.checking() {
        result["navigating"] = Value::Bool(true);
    }
    if b.deferred {
        result["deferred"] = Value::Bool(true);
    }
    if include_selection {
        let mut bytes = 0;
        let selection = b
            .selected
            .iter()
            .filter_map(|idx| b.rows.get(*idx))
            .take(selection_count)
            .map(|r| &r.path)
            .take_while(|path| {
                bytes += path.len() + 3;
                bytes < crate::window_context::LIMIT
            })
            .collect::<Vec<_>>();
        result["truncated"] = json!(selection.len() != selection_count);
        result["selection"] = json!(selection);
    }
    result
}

// Preserve layout and exact counts when the window contains more than 1 MiB of
// paths. Clear the largest inactive sets first, then the active set if needed.
fn fit_snapshot(snapshot: &mut Value) {
    const LIMIT: usize = crate::window_context::LIMIT;
    let mut size = serde_json::to_vec(snapshot).map_or(usize::MAX, |v| v.len());
    if size <= LIMIT {
        return;
    }
    let mut groups = vec![];
    if let Some(tabs) = snapshot["tabs"].as_array() {
        for (i, t) in tabs.iter().enumerate() {
            for side in ["left", "right"] {
                if let Some(items) = t["panes"][side]["selection"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                {
                    groups.push((serde_json::to_vec(items).unwrap().len(), i, side));
                }
            }
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.0));
    for (bytes, i, side) in groups {
        if size <= LIMIT {
            break;
        }
        let pane = &mut snapshot["tabs"][i]["panes"][side];
        pane["selection"] = json!([]);
        pane["truncated"] = true.into();
        size = size.saturating_sub(bytes.saturating_sub(2));
    }
    if size > LIMIT {
        snapshot["selection"] = json!([]);
        snapshot["truncated"] = true.into();
        let i = snapshot["activeTab"].as_u64().unwrap_or_default() as usize;
        let side = side_name(snapshot["activePane"] == "right");
        if let Some(pane) = snapshot
            .get_mut("tabs")
            .and_then(|tabs| tabs.get_mut(i))
            .and_then(|tab| tab["panes"].get_mut(side))
        {
            pane["truncated"] = true.into();
        }
    }
}

struct Destination {
    tab: usize,
    right: bool,
    entity: EntityId,
    generation: u64,
}
struct Navigation {
    req: Incoming,
    destinations: Vec<Destination>,
    created: Vec<String>,
    foreground: bool,
    reader: Option<(Entity<Inspector>, Subscription)>,
}

impl Workspace {
    fn native_snapshot(&self, cx: &App) -> Value {
        let mut snapshot = pane_snapshot(self.current().read(cx), true);
        snapshot["schema"] = 2.into();
        snapshot["activeTab"] = self.active.into();
        snapshot["activeTabId"] = tab_key(self.tab().id).into();
        snapshot["activePane"] = side_name(tab_right(self.tab())).into();
        snapshot["tabs"]=Value::Array(self.tabs.iter().enumerate().map(|(i,t)|{
            let active=i==self.active;
            let right=tab_right(t);
            let left_data=pane_snapshot(t.left.view.read(cx),!active||right||self.shelf_focus);
            let right_data=tab_pane(t,true).map(|p|pane_snapshot(p.view.read(cx),!active||!right||self.shelf_focus)).unwrap_or_default();
            let pane=if right {&right_data} else {&left_data};
            let current=t.current().view.read(cx);
            let title=Path::new(&current.session.path).file_name().and_then(|x|x.to_str()).unwrap_or(&current.session.path);
            json!({"id":tab_key(t.id),"active":active,"title":title,"path":pane["path"],"activePane":side_name(right),
                   "view":pane["view"],"left":left_data["path"],"right":right_data["path"],"split":t.split,
                   "panes":{"left":left_data,"right":right_data}})
        }).collect());
        let pane = if tab_right(self.tab()) {
            "right"
        } else {
            "left"
        };
        if !self.shelf_focus && snapshot["truncated"] == true {
            snapshot["tabs"][self.active]["panes"][pane]["truncated"] = true.into();
        }
        snapshot
    }

    fn attach_bridge(
        &mut self,
        incoming: Option<Incoming>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(hwnd) = placement::hwnd(w) else {
            return;
        };
        let b = self.current();
        let session = &b.read(cx).session;
        let (tx, rx) = async_channel::bounded(16);
        let host = cli::Host::attach(hwnd, &session.roots, incoming.clone(), tx, true);
        let preview = session.preview;
        let mut pending = None;
        if incoming.is_some() || preview {
            let req = incoming.unwrap_or_else(|| Incoming {
                request_id: String::new(),
                token: String::new(),
                targets: vec![launch::Target {
                    folder: session.path.clone(),
                    selection: session.reveal.clone(),
                    preview: true,
                    ..Default::default()
                }],
                roots: session.roots.clone(),
                tab: None,
                pane: None,
                new_tab: false,
                split: false,
                background: false,
                maximized: session.maximized,
                wait: false,
                from_desktop: false,
                recycle_bin: false,
                shell_action: None,
            });
            let mut destinations = vec![];
            let mut created = vec![];
            for n in 0..req.targets.len() {
                let right = req.split && n == 1;
                let Some(tab) = self.tabs.get(if right { 0 } else { n }) else {
                    break;
                };
                let Some(pane) = tab_pane(tab, right) else {
                    break;
                };
                if !right {
                    created.push(tab_key(tab.id))
                }
                destinations.push(Destination {
                    tab: tab.id,
                    right,
                    entity: pane.view.entity_id(),
                    generation: pane.view.read(cx).generation,
                });
            }
            pending = Some(Navigation {
                req,
                destinations,
                created,
                foreground: true,
                reader: None,
            });
        }
        self.bridge = Some(Bridge {
            hwnd,
            publish: publisher(hwnd, host.clone()),
            queue: VecDeque::new(),
            pending,
            scheduled: false,
        });
        // Initial startup may complete asynchronously. Later requests remain
        // queued until each of the previous command's panes has settled.
        host.ready();
        cx.spawn_in(w, async move |this, cx| {
            while let Ok(req) = rx.recv().await {
                if this
                    .update_in(cx, |s, w, cx| {
                        if let Some(bridge) = s.bridge.as_mut() {
                            if bridge.queue.len() >= 24 {
                                let mut error =
                                    nav_error("busy", "The window navigation queue is full.", true);
                                error["token"] = req.token.into();
                                host.finish(error);
                            } else {
                                bridge.queue.push_back(req);
                                s.bridge_changed(w, cx);
                            }
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let this = cx.entity();
        cx.observe_in(&this, w, |s, _, w, cx| s.bridge_changed(w, cx))
            .detach();
        self.bridge_activation(w, cx);
        self.bridge_changed(w, cx);
    }

    fn bridge_activation(&self, w: &Window, _: &mut Context<Self>) {
        if let Some(bridge) = &self.bridge {
            if w.is_window_active() {
                cli::focused(bridge.hwnd);
            }
            if unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(bridge.hwnd as _) != 0
            } {
                cli::shown(bridge.hwnd);
            }
        }
    }

    fn bridge_changed(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        if bridge.scheduled {
            return;
        }
        bridge.scheduled = true;
        cx.defer_in(w, |s, w, cx| s.update_bridge(w, cx));
    }

    fn update_bridge(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(mut bridge) = self.bridge.take() else {
            return;
        };
        bridge.scheduled = false;
        if self.tabs.is_empty() {
            self.bridge = Some(bridge);
            return;
        }
        if unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(bridge.hwnd as _) != 0
        } {
            cli::shown(bridge.hwnd)
        }
        let mut response = None;
        if bridge.pending.is_none()
            && let Some(req) = bridge.queue.pop_front()
        {
            let token = req.token.clone();
            match self.start_navigation(req, bridge.hwnd, w, cx) {
                Ok(nav) => bridge.pending = Some(nav),
                Err(mut err) => {
                    err["token"] = token.into();
                    response = Some(err)
                }
            }
        }
        if let Some(nav) = bridge.pending.as_mut()
            && let Some(mut result) = self.navigation_done(nav, w, cx)
        {
            result["token"] = nav.req.token.clone().into();
            response = Some(result);
            bridge.pending = None;
        }
        bridge.publish.send(Publication {
            snapshot: self.native_snapshot(cx),
            response,
        });
        let advance = bridge.pending.is_none() && !bridge.queue.is_empty();
        self.bridge = Some(bridge);
        if advance {
            self.bridge_changed(w, cx);
        }
    }

    fn start_navigation(
        &mut self,
        req: Incoming,
        hwnd: isize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::result::Result<Navigation, Value> {
        let fail = |code: &str, msg: &str| nav_error(code, msg, true);
        if self.settings.is_some()
            || self.services.is_some()
            || self.task_panel
            || self.locked(cx)
            || self
                .viewer
                .as_ref()
                .is_some_and(|v| req.background || v.read(cx).dirty(cx))
        {
            return Err(fail(
                "busy",
                "Finish the current operation or close the active dialog first.",
            ));
        }
        let named = if let Some(id) = req.tab.as_deref() {
            Some(
                self.tabs
                    .iter()
                    .position(|t| tab_key(t.id) == id)
                    .ok_or_else(|| fail("tab_not_found", "Tab no longer exists."))?,
            )
        } else {
            None
        };
        let preferred = named.unwrap_or(self.active);
        let side = req
            .pane
            .as_deref()
            .map(|s| s == "right")
            .unwrap_or(tab_right(&self.tabs[preferred]));
        if tab_pane(&self.tabs[preferred], side).is_none() {
            return Err(fail(
                "invalid_argument",
                "The target tab has no right pane.",
            ));
        }
        let foreground = !req.background;
        let mut plan = Vec::<(usize, bool)>::new();
        let count = self.tabs.len();
        let mut next = count;
        if req.targets.is_empty() {
            plan.push((preferred, side));
        } else if req.split {
            plan.extend([(count, false), (count, true)]);
            next += 1;
        } else if named.is_some() || req.pane.is_some() {
            if req.targets.len() != 1 {
                return Err(fail("invalid_argument", "Expected a single folder."));
            }
            plan.push((preferred, side));
        } else {
            for target in &req.targets {
                let key = files::path_key(Path::new(&target.folder));
                let existing = if req.new_tab {
                    None
                } else {
                    std::iter::once(preferred)
                        .chain((0..count).filter(|i| *i != preferred))
                        .filter(|index| !plan.iter().any(|(i, _)| i == index))
                        .find_map(|index| {
                            let tab = &self.tabs[index];
                            let first = tab_right(tab);
                            [first, !first].into_iter().find_map(|right| {
                                let b = tab_pane(tab, right)?.view.read(cx);
                                if req.recycle_bin {
                                    return (b.source == "bin").then_some((index, right));
                                }
                                (b.source.is_empty()
                                    && files::path_key(Path::new(&b.session.path)) == key)
                                    .then_some((index, right))
                            })
                        })
                };
                plan.push(existing.unwrap_or_else(|| {
                    next += 1;
                    (next - 1, false)
                }));
            }
        }
        if next > 24 {
            return Err(fail("tab_limit", "The window has reached its tab limit."));
        }
        if plan.is_empty()
            || plan
                .iter()
                .any(|&(i, _)| i < count && self.has_work(&self.tabs[i], cx))
        {
            return Err(fail("busy", "A file operation is in progress."));
        }
        if plan.iter().any(|&(i, right)| {
            i < count
                && !req.targets.is_empty()
                && tab_pane(&self.tabs[i], right)
                    .is_some_and(|pane| pane.view.read(cx).is_shelf_panel())
        }) {
            return Err(fail("busy", "Choose a directory pane."));
        }
        let keep_focus = if foreground { None } else { w.focused(cx) };
        if foreground {
            if let Some(viewer) = self.viewer.take() {
                viewer.update(cx, |v, cx| v.close(w, cx));
            }
            self.drawer = false;
            let origin = cli::Origin::capture();
            let maximize = req.maximized;
            cx.foreground_executor()
                .spawn(async move {
                    origin.show_owned(hwnd, maximize);
                })
                .detach();
        }
        let mut session = self.current().read(cx).session.clone();
        session.config = Value::Null;
        session.preview = false;
        session.reveal.clear();
        let mut created = vec![];
        let mut destinations = vec![];
        for (n, &(index, right)) in plan.iter().enumerate() {
            let target = req.targets.get(n);
            if index >= self.tabs.len() {
                let Some(first) = target else {
                    return Err(fail("invalid_argument", "A folder is required."));
                };
                let pair = if req.split {
                    req.targets.get(1).cloned()
                } else {
                    None
                };
                self.push(Self::target(&session, first.clone()), pair, w, cx);
                created.push(tab_key(self.tabs[index].id));
            }
            let tab = &self.tabs[index];
            let Some(pane) = tab_pane(tab, right) else {
                return Err(nav_error("not_ready", "The target pane was closed.", false));
            };
            if req.recycle_bin {
                pane.view.update(cx, |b, cx| b.browse_source("bin", w, cx));
            } else if index < count
                && let Some(target) = target
            {
                pane.view.update(cx, |b, cx| {
                    if target.folder != b.session.path || !b.source.is_empty() {
                        b.remember(cx);
                    }
                    // Explicit hidden targets must be known before enumeration.
                    // Keep the user's global hidden/system-file settings intact.
                    b.navigate(
                        Visit {
                            path: target.folder.clone(),
                            source: String::new(),
                            filter: String::new(),
                            search: Default::default(),
                            selection: target.selection.clone(),
                            position: Default::default(),
                        },
                        false,
                        w,
                        cx,
                    );
                });
            }
            // A handle-only activation must load the target before recording
            // the navigation generation. Explicit targets already called navigate().
            if pane.view.read(cx).deferred {
                pane.view.update(cx, |b, cx| b.reload(w, cx));
            }
            destinations.push(Destination {
                tab: tab.id,
                right,
                entity: pane.view.entity_id(),
                generation: pane.view.read(cx).generation,
            });
        }
        if foreground {
            self.activate(plan[0].0, plan[0].1, w, cx);
        } else if let Some(focus) = keep_focus {
            focus.focus(w, cx);
        }
        cx.notify();
        Ok(Navigation {
            req,
            destinations,
            created,
            foreground,
            reader: None,
        })
    }

    // Called only when GPUI delivers a pane/preview change. An operation is
    // complete only if the same entities, paths and exact selection survived.
    fn navigation_done(
        &mut self,
        nav: &mut Navigation,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Value> {
        let not_ready = |msg: &str| Some(nav_error("not_ready", msg, false));
        let preview_failed = || {
            Some(nav_error(
                "preview_failed",
                "The requested preview could not be displayed.",
                false,
            ))
        };
        let Some(first) = nav.destinations.first() else {
            return not_ready("The target tab could not be opened.");
        };
        if nav.destinations.len() != nav.req.targets.len().max(1) {
            return not_ready("Some target tabs could not be opened.");
        }
        if nav.foreground && self.current().entity_id() != first.entity {
            return not_ready("The active tab changed.");
        }
        let mut results = vec![];
        for (n, d) in nav.destinations.iter().enumerate() {
            let Some(tab) = self.tabs.iter().find(|t| t.id == d.tab) else {
                return not_ready("The requested tab was closed.");
            };
            let Some(pane) = tab_pane(tab, d.right).filter(|p| p.view.entity_id() == d.entity)
            else {
                return not_ready("The requested pane changed.");
            };
            let b = pane.view.read(cx);
            if b.generation != d.generation {
                return not_ready("The directory was changed during navigation.");
            }
            if b.busy || b.address.checking() {
                return None;
            }
            if !b.error.is_empty() {
                return not_ready(&b.error);
            }
            if !nav.req.recycle_bin
                && let Some(target) = nav.req.targets.get(n)
            {
                if !b.source.is_empty()
                    || files::path_key(Path::new(&b.session.path))
                        != files::path_key(Path::new(&target.folder))
                {
                    return not_ready("The directory changed during navigation.");
                }
                if !matches_selection(b, &target.selection) {
                    return not_ready("The requested selection could not be confirmed.");
                }
            }
            results.push(json!({"tabId":tab_key(d.tab),"pane":side_name(d.right),"ready":true,
                                "view":browser_view(b),"path":b.source.is_empty().then_some(&b.session.path),
                                "selectionCount":b.selected.len()}));
        }
        let preview = nav.req.targets.first().is_some_and(|target| target.preview);
        if preview {
            let Some(path) = nav.req.targets[0].selection.first() else {
                return preview_failed();
            };
            if nav.reader.is_none() {
                self.show_viewer(w, cx);
                let Some(viewer) = &self.viewer else {
                    return preview_failed();
                };
                let content = viewer.read(cx).inspector();
                let listener = cx.observe_in(&content, w, |s, _, w, cx| s.bridge_changed(w, cx));
                nav.reader = Some((content, listener));
            }
            let (reader, _) = nav.reader.as_ref()?;
            if self
                .viewer
                .as_ref()
                .is_none_or(|v| v.read(cx).inspector().entity_id() != reader.entity_id())
            {
                return preview_failed();
            }
            if !reader.read(cx).preview_result(path)? {
                return preview_failed();
            }
        }
        let mut reply = json!({"status":"ready","ok":true,"safeToRetry":false,"tabId":tab_key(first.tab),
            "results":results,"previewed":preview,"createdTabs":nav.created});
        // Only dispatch once, after the directory and *entire* selection have
        // been confirmed. A successful handoff is not a completed file job.
        if let Some(action) = nav.req.shell_action.as_deref() {
            if !nav.foreground
                || nav.req.background
                || nav.req.split
                || nav.req.recycle_bin
                || preview
                || nav.req.targets.len() != 1
            {
                return Some(nav_error(
                    "invalid_argument",
                    "Expected one foreground file operation.",
                    false,
                ));
            }
            if self.viewer.is_some()
                || self.settings.is_some()
                || self.services.is_some()
                || self.task_panel
                || self.locked(cx)
                || self.has_work(self.tab(), cx)
            {
                return Some(nav_error("busy", "The window is busy.", false));
            }
            let pane = self.current();
            let accepted = match action {
                "monitor" if pane.read(cx).selected.is_empty() => {
                    self.open_services(true, w, cx);
                    self.services.as_ref().is_some_and(|panel| {
                        panel.update(cx, |s, _| s.request_monitor_editor());
                        true
                    })
                }
                "transfer" if pane.read(cx).can_send_selection() => {
                    self.open_services(false, w, cx);
                    self.services.is_some()
                }
                _ => pane.update(cx, |b, cx| b.shell_operation(action, w, cx)),
            };
            if !accepted {
                return Some(nav_error(
                    "invalid_argument",
                    "This action is not available for the selected items.",
                    false,
                ));
            }
            reply["shellAction"] = json!(action);
        }
        Some(reply)
    }
}

fn matches_selection(b: &Browser, paths: &[String]) -> bool {
    if b.selected.len() != paths.len() {
        return false;
    }
    if paths.is_empty() {
        return true;
    }
    let selected = b
        .selected
        .iter()
        .filter_map(|idx| b.rows.get(*idx))
        .map(|row| files::path_key(Path::new(&row.path)))
        .collect::<std::collections::HashSet<_>>();
    paths
        .iter()
        .all(|path| selected.contains(&files::path_key(Path::new(path))))
}

#[cfg(test)]
mod native_bridge_tests {
    use super::{Outbox, Publication, fit_snapshot};
    use serde_json::json;
    #[test]
    fn outbox_collapses_repaints_without_losing_navigation_acks() {
        let q = Outbox::default();
        for i in 0..100 {
            q.push(Publication {
                snapshot: json!(i),
                response: (i == 20 || i == 40).then_some(json!(i)),
            });
        }
        assert_eq!(q.pop().unwrap().snapshot, 20);
        assert_eq!(q.pop().unwrap().snapshot, 40);
        assert_eq!(q.pop().unwrap().snapshot, 99);
        assert!(q.pop().is_none());
    }
    #[test]
    fn published_snapshot_keeps_live_selection_before_background_tabs() {
        let mut snapshot = json!({"selection":["C:\\test.txt"],"selectionCount":1,"truncated":false,
            "activeTab":0,"activePane":"left","tabs":[{"panes":{"left":{"selectionCount":1,"truncated":false},"right":
             {"selection":["x".repeat(crate::window_context::LIMIT)],"truncated":false,"selectionCount":1}}}]});
        fit_snapshot(&mut snapshot);
        assert!(serde_json::to_vec(&snapshot).unwrap().len() <= crate::window_context::LIMIT);
        assert_eq!(snapshot["selectionCount"], 1);
        assert_eq!(snapshot["truncated"], false);
        assert_eq!(snapshot["tabs"][0]["panes"]["right"]["truncated"], true);
        assert_eq!(snapshot["tabs"][0]["panes"]["right"]["selectionCount"], 1);
    }
}
