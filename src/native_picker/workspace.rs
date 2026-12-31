//! Native workspaces keep pane entities alive across tab changes. The modal
//! pickers use a single Browser without this workspace or its file actions.
mod caption;
mod resizer;
mod snapshot;
mod tab_actions;
use super::view::{Palette, glyph, icon_button};
use super::*;
use inspector::Inspector;

include!("automation_bridge.rs");
include!("resume.rs");

const RAIL_WIDTH: f32 = 184.;

struct Pane {
    view: Entity<Browser>,
    _subscriptions: [Subscription; 2],
}
struct Tab {
    id: usize,
    left: Pane,
    right: Option<Pane>,
    split: bool,
    use_right: bool,
}
impl Tab {
    fn panes(&self) -> impl Iterator<Item = &Pane> {
        std::iter::once(&self.left).chain(self.right.iter())
    }
    fn current(&self) -> &Pane {
        if self.use_right && self.split {
            self.right.as_ref().unwrap_or(&self.left)
        } else {
            &self.left
        }
    }
    fn other(&self) -> Option<&Pane> {
        if !self.split {
            return None;
        }
        if self.use_right {
            Some(&self.left)
        } else {
            self.right.as_ref()
        }
    }
}

#[derive(Clone)]
struct Reopen {
    left: String,
    right: Option<String>,
    use_right: bool,
}

pub(super) struct Workspace {
    pub(super) module: crate::module_status::Registration,
    bridge: Option<Bridge>,
    services: Option<Entity<services::Panel>>,
    persistence: Option<SessionWriter>,
    save_placement: bool,
    tabs: Vec<Tab>,
    shelf: Option<Pane>,
    shelf_focus: bool,
    active: usize,
    sequence: usize,
    closed: Vec<Reopen>,
    tab_scroll: ScrollHandle,
    tab_menu: Option<tab_actions::Menu>,
    preview: Entity<Inspector>,
    viewer: Option<Entity<quick_view::Viewer>>,
    settings: Option<Entity<settings::Settings>>,
    center: Entity<tasks::Center>,
    task_panel: bool,
    preview_open: bool,
    widths: resizer::Widths,
    rail: bool,
    drawer: bool,
    index: Arc<OnceLock<crate::index::IndexService>>,
    status: String,
    pub(super) update_notice: whats_new::Notice,
    title_path: String,
    watch: super::watch::DirectoryWatch,
}

impl Workspace {
    pub(super) fn new(
        session: Session,
        extra: Vec<launch::Target>,
        split: bool,
        incoming: Option<crate::automation::Incoming>,
        restored: Vec<SavedTab>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preview = cx.new(|cx| Inspector::new(session.dark, session.roots.clone(), cx));
        cx.subscribe_in(&preview, w, |s, _, _: &inspector::OpenFull, w, cx| {
            s.show_viewer(w, cx)
        })
        .detach();
        cx.subscribe_in(
            &preview,
            w,
            |s, _, event: &inspector::LinkLocation, w, cx| {
                if s.viewer.is_none() && s.preview_open && s.settings.is_none() && !s.locked(cx) {
                    s.new_tab_at(event.folder.clone(), event.target.clone(), w, cx);
                }
            },
        )
        .detach();
        let center = cx.new(|cx| tasks::Center::new(session.dark, true, cx));
        cx.observe(&center, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&center, w, |s, _, event: &tasks::Event, w, cx| {
            match event {
                tasks::Event::Attention => s.open_tasks(false, w, cx),
                tasks::Event::Close => s.close_tasks(w, cx),
                tasks::Event::ReviewCopy(record) => {
                    s.close_tasks(w, cx);
                    s.current()
                        .update(cx, |b, cx| b.open_copy_record(*record, w, cx));
                }
                tasks::Event::Location(path, reveal) => {
                    s.close_tasks(w, cx);
                    if s.tabs.len() >= 24 {
                        s.status =
                            t("最多打开 24 个标签页。", "You can open up to 24 tabs.").into();
                    } else {
                        let mut session = s.current().read(cx).session.clone();
                        session.path = path.clone();
                        session.reveal = reveal.clone();
                        s.push(session, None, w, cx);
                        s.activate(s.tabs.len() - 1, false, w, cx);
                    }
                }
                tasks::Event::Completed {
                    id,
                    outputs,
                    message,
                    warn,
                } => {
                    s.invalidate(Some(outputs), Some(*id), w, cx);
                    let active = s.current();
                    active.update(cx, |b, cx| b.notify_operation(message.clone(), *warn, cx));
                }
            }
            cx.notify();
        })
        .detach();
        let mut s = Self {
            module: crate::module_status::register(
                placement::hwnd(w).unwrap_or(0),
                &session.storage,
                crate::module_status::Role::Manager,
            ),
            bridge: None,
            services: None,
            persistence: None,
            save_placement: !incoming.as_ref().is_some_and(|r| r.background)
                && !session.preview
                && session.config["monitor"] != true
                && session.config["profileError"].is_null(),
            center,
            task_panel: false,
            tabs: vec![],
            shelf: None,
            shelf_focus: false,
            active: 0,
            sequence: 0,
            closed: vec![],
            preview,
            viewer: None,
            settings: None,
            preview_open: session.options.preview,
            widths: resizer::Widths::default(),
            rail: session.config["sidebarHidden"] != true,
            drawer: false,
            status: String::new(),
            update_notice: whats_new::Notice::Hidden,
            title_path: String::new(),
            tab_scroll: ScrollHandle::new(),
            tab_menu: None,
            index: Arc::new(OnceLock::new()),
            watch: super::watch::DirectoryWatch::new(w, cx),
        };
        cx.observe_window_activation(w, |workspace, w, cx| {
            workspace.bridge_activation(w, cx);
            if !w.is_window_active() && !workspace.tabs.is_empty() {
                workspace.drawer = false;
                workspace.tab_menu = None;
                workspace.current().update(cx, |b, cx| {
                    if b.marquee.is_some() {
                        b.cancel_marquee(true);
                        cx.notify();
                    }
                    b.ops.dismiss_menu();
                });
                cx.notify();
            }
        })
        .detach();
        cx.observe_window_appearance(w, |s, w, cx| {
            if s.tabs.is_empty() {
                return;
            }
            let session = &s.current().read(cx).session;
            let options = session.options.clone();
            if options.follows_system() && options.dark(cx) != session.dark {
                s.apply_options(&options, w, cx);
            }
        })
        .detach();
        let mut extra = extra.into_iter();
        let other = if split {
            Some(extra.next().unwrap_or_else(|| launch::Target {
                folder: session.path.clone(),
                ..Default::default()
            }))
        } else {
            None
        };
        if restored.is_empty() {
            s.push(session.clone(), other, w, cx);
            for target in extra.take(23) {
                let next = Self::target(&session, target);
                s.push(next, None, w, cx);
            }
            s.activate(0, false, w, cx);
        } else {
            s.restore_tabs(&session, restored, w, cx);
        }
        if session.config["desktopBin"] == true {
            s.current()
                .update(cx, |b, cx| b.browse_source("bin", w, cx));
        }
        if session.config["session"] == true {
            s.persistence = SessionWriter::start(
                session.storage.clone(),
                session.roots.clone(),
                s.snapshot(cx),
                s.session_key(cx),
            );
        }
        if let Some(e) = session.config["profileError"].as_str() {
            s.status = e.into();
        }
        if s.save_placement && session.config["desktopBin"] != true {
            s.check_upgrade(&session, cx);
        }
        s.attach_bridge(incoming, w, cx);
        if session.config["monitor"] == true {
            s.open_services(true, w, cx);
        }
        if session.config["showWelcome"] == true {
            s.open_settings(w, cx);
            if let Some(view) = &s.settings {
                view.update(cx, |v, cx| {
                    v.show_welcome(session.config["waitForLauncher"] == true, w, cx)
                });
            }
        }
        s
    }
    pub(super) fn launcher_ready(&mut self, cx: &mut Context<Self>) {
        self.module.refresh();
        if let Some(settings) = &self.settings {
            settings.update(cx, |v, cx| v.launcher_ready(cx));
        }
    }

    fn target(base: &Session, target: launch::Target) -> Session {
        let mut s = base.clone();
        s.path = target.folder;
        s.reveal = target.selection;
        s.preview = target.preview;
        s
    }
    fn pane(
        &self,
        session: Session,
        initial: InitialRead,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let shared = self.index.clone();
        let view = cx.new(|cx| {
            let mut s = Browser::new(session, initial, w, cx);
            s.index = shared;
            s.ops.center = Some(self.center.clone());
            s.user_selection(cx);
            s
        });
        let changed = cx.observe_in(&view, w, |workspace, pane, w, cx| {
            if workspace.tabs.is_empty() {
                return;
            }
            if workspace.is_visible(pane.entity_id()) {
                if pane.entity_id() == workspace.current().entity_id() {
                    workspace.sync_preview(cx);
                }
                if pane.read(cx).dirty && pane.read(cx).ready_for_refresh() {
                    pane.update(cx, |s, cx| s.refresh_preserving(w, cx));
                }
                workspace.sync_watch(cx);
                cx.notify();
            }
            if workspace.current().entity_id() == pane.entity_id() {
                workspace.sync_title(w, cx);
            }
            workspace.bridge_changed(w, cx);
        });
        let events = cx.subscribe_in(&view, w, |workspace, pane, e: &PaneEvent, w, cx| {
            if workspace.tabs.is_empty() {
                return;
            }
            match e {
                PaneEvent::Shelf => workspace.toggle_shelf(w, cx),
                PaneEvent::Services(monitor) => workspace.open_services(*monitor, w, cx),
                PaneEvent::ShelfUpdated(open) => {
                    if let Some(shelf) = &workspace.shelf {
                        shelf.view.update(cx, |b, cx| b.refresh_preserving(w, cx));
                    } else if *open
                        && workspace.settings.is_none()
                        && workspace.viewer.is_none()
                        && !workspace.task_panel
                    {
                        workspace.toggle_shelf(w, cx);
                    }
                }
                PaneEvent::ShelfSource(source) => {
                    workspace.focus_folder(w, cx);
                    workspace
                        .current()
                        .update(cx, |b, cx| b.browse_source(source, w, cx));
                }
                PaneEvent::ShelfFolder(folder, reveal) => {
                    workspace.focus_folder(w, cx);
                    workspace.current().update(cx, |b, cx| {
                        b.go_and_select(folder.clone(), reveal.clone(), w, cx);
                    });
                }
                PaneEvent::OpenTab(path) => {
                    workspace.drawer = false;
                    workspace.new_tab(path.clone(), w, cx);
                }
                PaneEvent::PlaceMenu(path, at) => {
                    workspace.place_menu(path.clone(), *at, cx);
                }
                PaneEvent::LocateTab(path) => {
                    if let Some(dir) = Path::new(path).parent().filter(|p| p.is_absolute()) {
                        workspace.new_tab_at(
                            dir.to_string_lossy().into_owned(),
                            Some(path.clone()),
                            w,
                            cx,
                        );
                    }
                }
                PaneEvent::Preview => {
                    if workspace.current().entity_id() == pane.entity_id() {
                        workspace.show_viewer(w, cx);
                    }
                }
                PaneEvent::RefreshPreview(path) => {
                    if workspace.preview_open
                        && workspace.viewer.is_none()
                        && workspace.current().entity_id() == pane.entity_id()
                    {
                        workspace.preview.update(cx, |i, cx| i.reread(path, cx));
                    }
                }
                PaneEvent::Refresh => workspace.invalidate(None, None, w, cx),
                PaneEvent::Reveal(paths) => workspace.invalidate(Some(paths), None, w, cx),
                PaneEvent::Activate => workspace.focus_pane(pane.entity_id(), w, cx),
            }
        });
        Pane {
            view,
            _subscriptions: [changed, events],
        }
    }
    fn push(
        &mut self,
        session: Session,
        other: Option<launch::Target>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_tab(session, other, InitialRead::Now, w, cx);
    }
    fn push_tab(
        &mut self,
        session: Session,
        other: Option<launch::Target>,
        initial: InitialRead,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let right = other.map(|r| self.pane(Self::target(&session, r), initial, w, cx));
        let left = self.pane(session, initial, w, cx);
        self.sequence += 1;
        self.tabs.push(Tab {
            id: self.sequence,
            split: right.is_some(),
            left,
            right,
            use_right: false,
        });
    }
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    fn toggle_shelf(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.locked(cx) {
            return;
        }
        if let Some(pane) = &self.shelf {
            let b = pane.view.read(cx);
            if b.ops.active()
                || b.archives.active()
                || b.saving
                || b.bulk.active()
                || b.journal.active()
                || b.favorites.saving(cx)
            {
                return;
            }
            self.shelf = None;
        } else {
            let mut session = self.tab().current().view.read(cx).session.clone();
            session.reveal.clear();
            session.config["source"] = json!("shelf");
            let pane = self.pane(session, InitialRead::Now, w, cx);
            pane.view.update(cx, |b, _| {
                b.session.config["source"] = Value::Null;
            });
            self.shelf = Some(pane);
        }
        self.drawer = false;
        self.activate(self.active, self.tab().use_right, w, cx);
    }
    fn focus_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.activate(self.active, self.tab().use_right, w, cx);
    }
    fn current(&self) -> Entity<Browser> {
        if self.shelf_focus
            && let Some(pane) = &self.shelf
        {
            return pane.view.clone();
        }
        self.tab().current().view.clone()
    }
    fn is_visible(&self, id: EntityId) -> bool {
        if let Some(shelf) = &self.shelf {
            return id == shelf.view.entity_id() || id == self.tab().current().view.entity_id();
        }
        self.tab().left.view.entity_id() == id
            || self.tab().split
                && self
                    .tab()
                    .right
                    .as_ref()
                    .is_some_and(|p| p.view.entity_id() == id)
    }
    fn side_path(&self, cx: &App) -> Option<String> {
        let other = if self.shelf.is_some() {
            if !self.shelf_focus {
                return None;
            }
            self.tab().current().view.read(cx)
        } else {
            self.tab().other()?.view.read(cx)
        };
        if other.source.is_empty() && !other.busy {
            Some(other.session.path.clone())
        } else {
            None
        }
    }
    fn sync_preview(&self, cx: &mut Context<Self>) {
        self.sync_preview_selection(false, cx)
    }
    fn sync_preview_selection(&self, explicit: bool, cx: &mut Context<Self>) {
        if !self.preview_open {
            return;
        }
        let pane = self.current();
        let active = pane.read(cx);
        let count = active.selected.len();
        let row = if count == 1 {
            active.at().cloned()
        } else {
            None
        };
        let reading = active
            .selected
            .iter()
            .next()
            .filter(|_| row.is_some())
            .and_then(|i| active.folder_reading(*i));
        self.preview.update(cx, |i, cx| {
            i.show_selection(row, count, explicit, cx);
            i.show_folder_size(reading, cx);
        });
    }
    fn sync_watch(&mut self, cx: &mut Context<Self>) {
        let paths = self
            .tab()
            .panes()
            .filter(|p| self.is_visible(p.view.entity_id()))
            .filter_map(|p| {
                let v = p.view.read(cx);
                v.source.is_empty().then(|| v.session.path.clone())
            })
            .collect();
        self.watch.set(paths);
    }
    pub(super) fn watch_refresh(
        &mut self,
        changes: &watch::Batch,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(shelf) = &self.shelf
            && shelf.view.read(cx).shelf_changed(changes)
        {
            shelf.view.update(cx, |b, cx| b.refresh_preserving(w, cx));
        }
        for pane in self.tab().panes() {
            let current = pane.view.read(cx);
            if !self.is_visible(pane.view.entity_id()) || !current.source.is_empty() {
                continue;
            }
            let Some(group) = changes.get(&files::path_key(Path::new(&current.session.path)))
            else {
                continue;
            };
            pane.view.update(cx, |b, cx| {
                b.invalidate_content(Some(group), cx);
                b.refresh_preserving(w, cx)
            });
        }
    }
    fn invalidate(
        &mut self,
        changes: Option<&[String]>,
        job: Option<usize>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for pane in self
            .tabs
            .iter()
            .flat_map(Tab::panes)
            .chain(self.shelf.iter())
        {
            if self.is_visible(pane.view.entity_id()) {
                pane.view.update(cx, |s, cx| {
                    // Search has its own revision-driven refresh. A transfer
                    // can finish before its index write becomes visible.
                    if s.source == "search" && changes.is_some() {
                        return;
                    }
                    // The Recycle Bin verifies and reloads its ticket list itself.
                    if s.source == "bin" && s.bin.active() {
                        return;
                    }
                    if s.source.is_empty()
                        && let Some(paths) = changes
                    {
                        let directory = files::path_key(Path::new(&s.session.path));
                        let moved = paths
                            .iter()
                            .filter(|p| {
                                Path::new(p)
                                    .parent()
                                    .is_some_and(|parent| files::path_key(parent) == directory)
                            })
                            .cloned()
                            .collect::<Vec<_>>();
                        s.next_selection.offer(job, moved);
                    }
                    s.refresh_preserving(w, cx);
                });
            } else {
                pane.view.update(cx, |s, _| s.dirty = true);
            }
        }
        cx.notify();
    }
    fn open_tasks(&mut self, closing: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || self.viewer.is_some() || self.locked(cx) {
            return;
        }
        let view = self.current();
        self.drawer = false;
        if !closing && !self.center.read(cx).busy() && view.read(cx).recycle_badge().is_some() {
            view.update(cx, |view, cx| view.show_recycle(cx));
            return;
        }
        self.task_panel = true;
        let dark = view.read(cx).session.dark;
        self.center.update(cx, |s, cx| s.open(closing, dark, w, cx));
        cx.notify();
    }
    fn close_tasks(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.task_panel = false;
        self.current().read(cx).focus.clone().focus(w, cx);
        cx.notify();
    }
    fn locked(&self, cx: &App) -> bool {
        let v = self.current();
        let b = v.read(cx);
        b.saving
            || b.creating
            || b.history_menu.is_some()
            || b.ops.modal()
            || b.bulk.modal()
            || b.archives.modal()
            || b.bin.modal()
            || b.journal.modal()
    }
    fn has_work(&self, t: &Tab, cx: &App) -> bool {
        t.panes().any(|p| {
            let b = p.view.read(cx);
            b.saving
                || b.ops.active()
                || b.favorites.saving(cx)
                || b.bulk.active()
                || b.archives.active()
                || b.bin.active()
                || b.journal.active()
        })
    }
    pub(super) fn can_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self
            .viewer
            .as_ref()
            .is_some_and(|v| v.update(cx, |v, cx| v.block_close(cx)))
        {
            return false;
        }
        if services::active() || self.services.as_ref().is_some_and(|p| p.read(cx).busy()) {
            if self.services.is_none() {
                self.open_services(false, w, cx);
            }
            return false;
        }
        if self.center.read(cx).busy() {
            if self.settings.is_none() && self.viewer.is_none() && !self.locked(cx) {
                self.open_tasks(true, w, cx);
            } else {
                self.status = t(
                    "文件操作尚未完成，请稍后关闭窗口。",
                    "A file operation is in progress. Close the window when it finishes.",
                )
                .into();
                cx.notify();
            }
            return false;
        }
        if self.settings.as_ref().is_some_and(|s| s.read(cx).busy(cx)) {
            return false;
        }
        if self.tabs.iter().any(|t| self.has_work(t, cx))
            || files::copies_active()
            || self.shelf.as_ref().is_some_and(|p| {
                let v = p.view.read(cx);
                v.ops.active()
                    || v.saving
                    || v.archives.active()
                    || v.journal.active()
                    || v.favorites.saving(cx)
            })
        {
            self.status = t(
                "文件操作尚未完成，请稍后关闭窗口。",
                "A file operation is in progress. Close the window when it finishes.",
            )
            .into();
            cx.notify();
            return false;
        }
        self.persist(cx);
        if let Some(writer) = &mut self.persistence
            && let Err(message) = writer.finish()
            && !writer.warned
        {
            writer.warned = true;
            self.status = crate::i18n::fmt!("{message} 再次关闭时将重试，仍失败则不保存本次标签页。","{message} Close again to retry. If that fails, close without saving these tabs.";message);
            cx.notify();
            return false;
        }
        if self.save_placement
            && let Err(error) = startup::remember(&self.current().read(cx).session, w, cx)
        {
            // Window geometry must never prevent a safe close.
            eprintln!("{error}");
        }
        if let Some(service) = self.index.get() {
            service.request_stop();
        }
        true
    }
    fn sync_title(&mut self, w: &mut Window, cx: &App) {
        let b = self.tab().current().view.read(cx);
        let path = b
            .virtual_location()
            .map_or(b.session.path.as_str(), |(name, _)| name);
        if path == self.title_path {
            return;
        }
        self.title_path = path.to_owned();
        let title = crate::module_status::browser_title(path);
        w.set_window_title(&title);
    }
    fn activate(&mut self, index: usize, right: bool, w: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.status.clear();
        self.active = index;
        let tab = &mut self.tabs[index];
        tab.use_right = right && tab.split && tab.right.is_some();
        self.shelf_focus = false;
        let current = self.current();
        for p in self.tabs.iter().flat_map(Tab::panes) {
            let visible = self.is_visible(p.view.entity_id());
            if visible != p.view.read(cx).visible {
                p.view.update(cx, |v, cx| {
                    v.visible = visible;
                    v.ops.dismiss_menu();
                    if !visible {
                        v.user_selection(cx);
                        v.sizes.suspend();
                        v.cancel_marquee(false);
                        v.tiles.begin_frame();
                        v.icons.trim_grid(cx);
                        v.dirty = true;
                    } else if v.deferred {
                        v.reload(w, cx);
                    } else if v.dirty && !v.busy {
                        v.refresh_preserving(w, cx);
                    }
                });
            }
        }
        current.read(cx).focus.clone().focus(w, cx);
        self.tab_scroll.scroll_to_item(index);
        self.sync_title(w, cx);
        self.sync_watch(cx);
        self.sync_preview(cx);
        cx.notify();
    }
    fn focus_pane(&mut self, id: EntityId, w: &mut Window, cx: &mut Context<Self>) {
        if self.current().entity_id() == id || !self.is_visible(id) {
            return;
        }
        if self.locked(cx) {
            return;
        }
        if let Some(shelf) = &self.shelf {
            self.shelf_focus = shelf.view.entity_id() == id;
            let current = self.current();
            if self.shelf_focus {
                let path = self.tab().current().view.read(cx).session.path.clone();
                current.update(cx, |b, cx| {
                    b.session.path = path.clone();
                    b.location
                        .update(cx, |field, cx| field.set_value(path, w, cx));
                });
            }
            current.read(cx).focus.clone().focus(w, cx);
            self.sync_preview(cx);
            cx.notify();
            return;
        }
        let right = self.tab().left.view.entity_id() != id;
        self.activate(self.active, right, w, cx);
    }
    fn new_tab(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        self.new_tab_at(path, None, w, cx);
    }
    fn new_tab_at(
        &mut self,
        path: String,
        reveal: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.len() >= 24 {
            self.status = t("最多打开 24 个标签页。", "You can open up to 24 tabs.").into();
            cx.notify();
            return;
        }
        let mut s = self.current().read(cx).session.clone();
        s.reveal = reveal.into_iter().collect();
        s.preview = false;
        s.path = path;
        self.push(s, None, w, cx);
        if let Some(tab) = self.tabs.last() {
            tab.left
                .view
                .update(cx, |b, _| b.recent.record_new_tab = true);
        }
        self.activate(self.tabs.len() - 1, false, w, cx);
    }
    fn close_tab(&mut self, i: usize, w: &mut Window, cx: &mut Context<Self>) {
        if i >= self.tabs.len() {
            return;
        }
        let t = &self.tabs[i];
        if self.has_work(t, cx) {
            self.status = crate::i18n::t(
                "文件操作尚未完成，请稍后关闭窗口。",
                "A file operation is in progress. Close the window when it finishes.",
            )
            .into();
            cx.notify();
            return;
        }
        if self.tabs.len() == 1 {
            if self.can_close(w, cx) {
                w.remove_window();
            }
            return;
        }
        self.closed.push(Reopen {
            left: t.left.view.read(cx).session.path.clone(),
            right: t
                .right
                .as_ref()
                .filter(|_| t.split)
                .map(|p| p.view.read(cx).session.path.clone()),
            use_right: t.use_right,
        });
        if self.closed.len() > 12 {
            self.closed.remove(0);
        }
        self.tabs.remove(i);
        let next = if i < self.active {
            self.active - 1
        } else {
            self.active.min(self.tabs.len() - 1)
        };
        self.activate(next, self.tabs[next].use_right, w, cx);
    }
    fn reopen(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() >= 24 {
            return;
        }
        if let Some(t) = self.closed.pop() {
            let mut session = self.current().read(cx).session.clone();
            session.path = t.left;
            session.reveal.clear();
            self.push(
                session,
                t.right.map(|folder| launch::Target {
                    folder,
                    ..Default::default()
                }),
                w,
                cx,
            );
            self.activate(self.tabs.len() - 1, t.use_right, w, cx);
        }
    }
    fn split(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.shelf.is_some() {
            self.toggle_shelf(w, cx);
            if self.shelf.is_some() || self.tab().split {
                return;
            }
        }
        let i = self.active;
        if self.tabs[i].split {
            if self.has_work(&self.tabs[i], cx) {
                return;
            }
            if self.tabs[i].use_right {
                let t = &mut self.tabs[i];
                std::mem::swap(&mut t.left, t.right.as_mut().unwrap());
            }
            self.tabs[i].split = false;
        } else {
            if self.tabs[i].right.is_none() {
                let mut s = self.tabs[i].left.view.read(cx).session.clone();
                s.reveal.clear();
                let pane = self.pane(s, InitialRead::Now, w, cx);
                self.tabs[i].right = Some(pane);
            }
            self.tabs[i].split = true;
        }
        self.activate(i, false, w, cx);
    }
    fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_open = !self.preview_open;
        if self.preview_open {
            self.sync_preview_selection(true, cx);
        } else {
            self.preview.update(cx, |v, cx| v.show(None, 0, cx));
        }
        cx.notify();
    }
    fn transfer(&mut self, moving: bool, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(dest) = self.side_path(cx) {
            self.current()
                .update(cx, |b, cx| b.transfer_to(dest, moving, w, cx));
        }
    }
    fn compact_navigation(&self, width: f32) -> bool {
        width < 830.
            || (width < 970. && (self.tab().split || self.shelf.is_some()) && self.preview_open)
    }
    fn toggle_rail(&mut self, w: &Window, cx: &mut Context<Self>) {
        if self.compact_navigation(f32::from(w.viewport_size().width)) {
            self.drawer = !self.drawer;
        } else {
            self.rail = !self.rail;
            self.drawer = false;
        }
        cx.notify();
    }
    fn show_viewer(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.is_some() || self.settings.is_some() || self.locked(cx) {
            return;
        }
        if let Some(viewer) = quick_view::Viewer::open(self.current(), &self.preview, w, cx) {
            self.drawer = false;
            let detail = viewer.read(cx).inspector();
            cx.subscribe_in(
                &detail,
                w,
                |s, source, event: &inspector::LinkLocation, w, cx| {
                    if let Some(active) = s.viewer.clone()
                        && active.read(cx).inspector().entity_id() == source.entity_id()
                    {
                        active.update(cx, |v, cx| v.close(w, cx));
                        s.new_tab_at(event.folder.clone(), event.target.clone(), w, cx);
                    }
                },
            )
            .detach();
            cx.subscribe(&viewer, |s, _, _: &quick_view::Closed, cx| {
                s.viewer = None;
                cx.notify()
            })
            .detach();
            self.viewer = Some(viewer);
            cx.notify();
        }
    }
    fn open_services(&mut self, monitor: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.services.is_some()
            || self.settings.is_some()
            || self.viewer.is_some()
            || self.task_panel
            || self.locked(cx)
        {
            return;
        }
        self.drawer = false;
        let pane = self.current();
        let other = if self.shelf.is_some() {
            None
        } else {
            self.side_path(cx).map(|path| (path, self.tab().use_right))
        };
        let panel = cx.new(|cx| services::Panel::new(pane, monitor, other, w, cx));
        cx.subscribe_in(&panel, w, |s, _, _: &services::Close, w, cx| {
            s.services = None;
            let pane = s.current();
            pane.read(cx).focus.clone().focus(w, cx);
            pane.update(cx, |v, cx| v.refresh_preserving(w, cx));
            cx.notify();
        })
        .detach();
        self.services = Some(panel);
        cx.notify();
    }
    fn open_settings(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || self.viewer.is_some() || self.locked(cx) {
            return;
        }
        self.drawer = false;
        let session = self.current().read(cx).session.clone();
        self.module.refresh();
        let settings = cx.new(|cx| settings::Settings::new(&session, &self.index, w, cx));
        cx.subscribe_in(
            &settings,
            w,
            |s, _, event: &settings::Event, w, cx| match event {
                settings::Event::Close => {
                    s.settings = None;
                    s.current().read(cx).focus.clone().focus(w, cx);
                    cx.notify();
                }
                settings::Event::Uninstall => {
                    let result = if s.can_close(w, cx) {
                        crate::uninstall::open()
                    } else {
                        Err(t(
                            "请先完成或取消正在进行的操作。",
                            "Finish or cancel active tasks first.",
                        )
                        .into())
                    };
                    match result {
                        Ok(()) => w.remove_window(),
                        Err(e) => {
                            if let Some(v) = &s.settings {
                                v.update(cx, |v, cx| v.error(e, cx));
                            }
                        }
                    }
                }
                settings::Event::Changed(options) => s.apply_options(options, w, cx),
            },
        )
        .detach();
        self.settings = Some(settings);
        cx.notify();
    }
    fn apply_options(
        &mut self,
        options: &settings::Options,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dark = options.dark(cx);
        let current = self.current();
        let pane = current.read(cx);
        let preview_changed = pane.session.options.preview != options.preview;
        if (pane.session.options.language != options.language
            || pane.session.options.tips != options.tips)
            && pane.session.roots.is_empty()
        {
            let storage = pane.session.storage.clone();
            cx.background_executor()
                .spawn(async move {
                    let target = crate::packages::desktop::launcher(None);
                    crate::background::Profile::new(storage, vec![], target)
                        .display_preferences_changed();
                })
                .detach();
        }
        if dark != pane.session.dark {
            crate::native_picker::appearance::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                Some(w),
                cx,
            );
        }
        for pane in self
            .tabs
            .iter()
            .flat_map(Tab::panes)
            .chain(self.shelf.iter())
        {
            pane.view.update(cx, |b, cx| {
                let old = &b.session.options;
                let refresh = old.hidden != options.hidden || old.protected != options.protected;
                if old.hidden != options.hidden {
                    b.session.show_hidden = options.hidden;
                }
                let pins_changed = old.explorer_pins != options.explorer_pins;
                b.session.options = options.clone();
                if pins_changed {
                    b.refresh_explorer_pins(true, cx);
                }
                b.session.dark = dark;
                b.filter.update(cx, |f, cx| {
                    f.set_placeholder(Browser::filter_title(&b.source), w, cx)
                });
                b.folder_input.update(cx, |f, cx| {
                    f.set_placeholder(t("文件夹名称", "Folder name"), w, cx)
                });
                if refresh && b.source != "bin" {
                    b.refresh_preserving(w, cx);
                }
                cx.notify();
            });
        }
        self.preview.update(cx, |i, cx| i.set_dark(dark, cx));
        if let Some(viewer) = &self.viewer {
            viewer.update(cx, |v, cx| v.appearance(dark, cx));
        }
        if let Some(settings) = &self.settings {
            settings.update(cx, |s, cx| s.appearance(dark, w, cx));
        }
        cx.refresh_windows();
        if preview_changed && self.preview_open != options.preview {
            self.toggle_preview(cx);
        }
        self.module.refresh();
        self.title_path.clear();
        self.sync_title(w, cx);
        cx.notify();
    }
    fn keyboard(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key == "escape" && cx.stop_active_drag(w) {
            cx.stop_propagation();
            return;
        }
        if self.tab_menu.is_some() {
            self.menu_key(e, w, cx);
            return;
        }
        if let Some(panel) = &self.services {
            panel.update(cx, |p, cx| p.key(e, cx));
            return;
        }
        if self.task_panel {
            self.center.update(cx, |s, cx| s.key(e, cx));
            return;
        }
        if let Some(settings) = &self.settings {
            settings.update(cx, |s, cx| s.key(e, w, cx));
            return;
        }
        if let Some(viewer) = &self.viewer {
            viewer.update(cx, |s, cx| s.key(e, w, cx));
            return;
        }
        if self.drawer && e.keystroke.key == "escape" {
            self.drawer = false;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        let current = self.current();
        let pane = current.read(cx);
        if self.locked(cx) || pane.marquee.is_some() {
            current.update(cx, |b, cx| b.keyboard(e, w, cx));
            return;
        }
        let list = pane.focus.is_focused(w);
        if list
            && e.keystroke.key == "escape"
            && !pane.ops.active()
            && !pane.journal.active()
            && !cx.has_active_drag()
            && self.center.update(cx, |c, cx| c.hide_float(cx))
        {
            cx.stop_propagation();
            return;
        }
        let pane = current.read(cx);
        let media = self.preview_open && list && self.preview.read(cx).has_media();
        if list
            && e.keystroke.key == "escape"
            && !pane.ops.active()
            && self.update_notice != whats_new::Notice::Hidden
        {
            self.update_notice = whats_new::Notice::Hidden;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(event) = keys::browser(e, cx, &pane.source, list, media) else {
            return;
        };
        let e = event.as_ref();
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if key == "f12" && !m.control && !m.alt && !m.shift {
            if !e.is_held {
                self.open_tasks(false, w, cx);
            }
            cx.stop_propagation();
            return;
        }
        if self.preview_open
            && pane.focus.is_focused(w)
            && self.preview.update(cx, |i, cx| i.media_key(e, cx))
        {
            cx.stop_propagation();
            return;
        }
        let pane = current.read(cx);
        let i = self.active;
        let count = self.tabs.len();
        let path = pane.session.path.clone();
        match (key, m.control, m.shift, m.alt) {
            ("f10", false, false, false) | ("," | "comma", true, false, false) if !e.is_held => {
                self.open_settings(w, cx)
            }
            ("h" | "f7" | "d", _, _, _) if pane.source == "bin" => {
                current.update(cx, |b, cx| b.keyboard(e, w, cx));
                return;
            }
            ("h", true, false, false) if !e.is_held => current.update(cx, |b, cx| {
                b.session.show_hidden = !b.session.show_hidden;
                b.refresh_preserving(w, cx);
                cx.notify();
            }),
            ("f7", false, false, false) if !e.is_held => current.update(cx, |b, cx| {
                b.change_view(
                    match b.tile_edge {
                        0 => 56,
                        56 => 96,
                        96 => 16,
                        16 => 20,
                        _ => 0,
                    },
                    cx,
                )
            }),
            ("d", true, false, false) if !e.is_held => {
                current.update(cx, |b, cx| b.toggle_favorite(cx))
            }
            ("t", true, false, false) if !e.is_held => self.new_tab(path, w, cx),
            ("t", true, true, false) if !e.is_held => self.reopen(w, cx),
            ("w" | "f4", true, false, false) if !e.is_held => self.close_tab(i, w, cx),
            ("tab", true, _, false) | ("pageup" | "pagedown", true, false, false) => {
                let prev = m.shift || key == "pageup";
                let next = (i + if prev { count - 1 } else { 1 }) % count;
                self.activate(next, self.tabs[next].use_right, w, cx);
            }
            ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9", true, false, false) => {
                let n = if key == "9" {
                    count - 1
                } else {
                    key.parse::<usize>().unwrap() - 1
                };
                if n < count {
                    self.activate(n, self.tabs[n].use_right, w, cx);
                }
            }
            ("n", true, false, false) if !e.is_held => {
                if let Err(e) = spawn_window(&path, &pane.session.roots, true) {
                    self.status = e;
                    cx.notify();
                }
            }
            ("f3", false, false, false) | ("s", true, true, false) if !e.is_held => {
                self.toggle_shelf(w, cx)
            }
            ("f6", false, false, false) if self.shelf.is_some() => {
                let target = if self.shelf_focus {
                    self.tab().current()
                } else {
                    self.shelf.as_ref().unwrap()
                };
                self.focus_pane(target.view.entity_id(), w, cx);
            }
            ("f9", false, false, false) if !e.is_held => self.split(w, cx),
            ("f8", false, false, false) | ("p", false, false, true) if !e.is_held => {
                self.toggle_preview(cx)
            }
            ("f6", false, false, false) if self.tab().split => {
                self.activate(i, !self.tab().use_right, w, cx)
            }
            ("b", true, false, false) if !e.is_held => {
                self.toggle_rail(w, cx);
            }
            _ => {
                current.update(cx, |b, cx| b.keyboard(e, w, cx));
                return;
            }
        }
        cx.stop_propagation();
    }
}

fn label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(path)
        .to_owned()
}

use gpui_component::tooltip::Tooltip;
fn toggle(
    id: &'static str,
    icon: &'static str,
    title: &'static str,
    hotkey: &'static str,
    on: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(title)
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded_md()
        .px_2()
        .h(px(30.))
        .cursor_pointer()
        .text_size(px(13.))
        .text_color(if on { p.active } else { p.dim })
        .when(on, |d| d.bg(p.soft))
        .hover(move |d| {
            d.bg(if on { p.soft } else { p.over })
                .text_color(if on { p.active } else { p.ink })
        })
        .tooltip(view::hint(title, hotkey))
        .child(glyph(icon))
        .child(title)
}
impl Workspace {
    // Only the locations scroll. Keep the footer anchored in both the
    // permanent rail and the drawer, outside the picker's navigation.
    fn navigation(&self, width: f32, p: Palette, cx: &mut Context<Self>) -> Div {
        let locations = self
            .current()
            .update(cx, |b, cx| b.sidebar_view(p, self.shelf.is_some(), cx));
        let settings = div()
            .id("workspace-settings")
            .role(Role::Button)
            .aria_label(t("设置", "Settings"))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .h(px(24.))
            .rounded_md()
            .hover(move |d| d.bg(p.over))
            .child(glyph("\u{e713}").text_color(p.dim))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(t("设置", "Settings")),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(p.dim)
                    .child(keys::label(cx, keys::Scope::Main, "F10")),
            )
            .tooltip(view::hint(t("打开设置", "Open settings"), "F10 · Ctrl+,"))
            .on_click(cx.listener(|s, _, w, cx| {
                cx.stop_propagation();
                s.open_settings(w, cx);
            }));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.edge)
            .child(locations)
            .child(
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(p.edge)
                    .px_2()
                    .py_1()
                    .child(settings),
            )
    }
    fn strip(&self, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let center = self.center.read(cx);
        let recycle = if center.busy() {
            None
        } else {
            self.current().read(cx).recycle_badge()
        };
        let busy = center.busy() || recycle.is_some();
        let (caption, attention) = recycle.map_or_else(|| center.badge(), |label| (label, false));
        let narrow = w.viewport_size().width < px(940.);
        let tasks = div()
            .id("task-center")
            .role(Role::Button)
            .aria_label(t("文件操作中心", "File operations"))
            .text_color(p.dim)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(px(28.))
            .px_2()
            .rounded_md()
            .cursor_pointer()
            .text_size(px(12.))
            .when(busy || attention || self.task_panel, |d| {
                d.bg(p.soft)
                    .text_color(if attention { p.danger } else { p.active })
            })
            .hover(move |d| d.bg(p.over))
            .tooltip(view::hint(t("文件操作中心", "File operations"), "F12"))
            .child(glyph("\u{e896}"))
            .when(!narrow || busy, |d| d.child(caption))
            .on_click(cx.listener(|s, _, w, cx| s.open_tasks(false, w, cx)));
        let mut tabs = div()
            .id("work-tabs")
            .flex_1()
            .flex()
            .h_full()
            .items_center()
            .gap_1()
            .min_w_0()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);
        for (i, tab) in self.tabs.iter().enumerate() {
            let part = tab.current().view.read(cx);
            let path = part.session.path.clone();
            let title = match part.source.as_str() {
                "search" => part.search_tab_title(cx),
                "shelf" => t("暂存", "Shelf").into(),
                "recent" => t("最近", "Recent").into(),
                "bin" => t("回收站", "Recycle Bin").into(),
                _ => label(&path),
            };
            let selected = i == self.active;
            let tab_key = if i < 8 {
                format!("Ctrl+{}", i + 1)
            } else if i + 1 == self.tabs.len() {
                "Ctrl+9".to_owned()
            } else {
                String::new()
            };
            tabs = tabs.child(
                div()
                    .id(("tab", tab.id))
                    .map(|row| self.tab_controls(row, tab.id, title.clone(), p, cx))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .h(px(28.))
                    .px_2()
                    .gap_2()
                    .max_w(px(192.))
                    .min_w(px(88.))
                    .rounded_md()
                    .text_color(if selected { p.ink } else { p.dim })
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.tab).font_weight(FontWeight::MEDIUM))
                    .hover(move |d| d.bg(if selected { p.tab } else { p.over }))
                    .tooltip(view::hint(
                        if part.source.is_empty() {
                            path.clone()
                        } else {
                            title.clone()
                        },
                        tab_key,
                    ))
                    .child(
                        glyph(if tab.split {
                            "\u{e89f}"
                        } else if let Some((_, icon)) = part.virtual_location() {
                            icon
                        } else if part.source == "search" {
                            "\u{e721}"
                        } else {
                            "\u{e8b7}"
                        })
                        .text_color(if selected {
                            p.active
                        } else {
                            p.dim
                        }),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(title))
                    .child(
                        div()
                            .id(("close-tab", tab.id))
                            .role(Role::Button)
                            .aria_label(t("关闭标签页", "Close tab"))
                            .text_color(p.subtle)
                            .tooltip(view::hint(
                                t("关闭标签页", "Close tab"),
                                if selected { "Ctrl+W · Ctrl+F4" } else { "" },
                            ))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(19.))
                            .rounded_sm()
                            .hover(move |d| d.bg(p.edge).text_color(p.danger))
                            .child(glyph("\u{e711}").text_size(px(10.)))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                cx.stop_propagation();
                                s.close_tab(i, w, cx);
                            })),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |s, _, w, cx| {
                            cx.stop_propagation();
                            s.close_tab(i, w, cx);
                        }),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if i < s.tabs.len() {
                            s.activate(i, s.tabs[i].use_right, w, cx);
                        }
                    })),
            );
        }
        let new = icon_button("plus", "\u{e710}", p)
            .role(Role::Button)
            .aria_label(t("新建标签页", "New tab"))
            .tooltip(view::hint(t("新建标签页", "New tab"), "Ctrl+T"))
            .on_click(cx.listener(|s, _, w, cx| {
                let path = s.current().read(cx).session.path.clone();
                s.new_tab(path, w, cx);
            }));
        let inline = self.tabs.len() <= 3
            && w.viewport_size().width >= px(510. + self.tabs.len() as f32 * 194.);
        let mut plus = Some(new);
        if inline {
            tabs = tabs.child(plus.take().unwrap());
        }
        tabs = tabs.child(caption::drag());
        div()
            .size_full()
            .flex()
            .items_center()
            .px_2()
            .gap_1()
            .text_size(px(13.))
            .child(
                icon_button("sidebar-switch", "\u{e700}", p)
                    .role(Role::Button)
                    .aria_label(t("显示或隐藏侧栏", "Toggle sidebar"))
                    .tooltip(view::hint(t("显示或隐藏侧栏", "Toggle sidebar"), "Ctrl+B"))
                    .on_click(cx.listener(|s, _, w, cx| s.toggle_rail(w, cx))),
            )
            .child(tabs)
            .children(plus)
            .child(caption::drag().flex_none().w(px(52.)))
            .child(tasks)
            .child(
                if narrow {
                    icon_button("file-history", "\u{e81c}", p)
                        .tooltip(view::hint(t("操作记录", "File history"), ""))
                } else {
                    toggle(
                        "file-history",
                        "\u{e81c}",
                        t("操作记录", "File history"),
                        "",
                        false,
                        p,
                    )
                }
                .on_click(
                    cx.listener(|s, _, w, cx| {
                        s.current().update(cx, |b, cx| b.journal_open(w, cx))
                    }),
                ),
            )
            .child(
                icon_button("transfer", "\u{e968}", p)
                    .role(Role::Button)
                    .aria_label(t("局域网互传", "LAN transfer"))
                    .tooltip(view::hint(t("局域网互传", "LAN transfer"), ""))
                    .on_click(cx.listener(|s, _, w, cx| s.open_services(false, w, cx))),
            )
    }
    fn monitor_button(p: Palette, label: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let title = t("文件夹监控", "Folder monitoring");
        view::command_icon("monitor", "\u{e9d9}", p, true, false)
            .role(Role::Button)
            .aria_label(title)
            .when(label, |d| {
                d.w_auto().px_2().gap_1().child(t("监控", "Monitor"))
            })
            .tooltip(view::hint(title, ""))
            .on_click(cx.listener(|s, _, w, cx| s.open_services(true, w, cx)))
    }
    fn commands(&self, p: Palette, available: f32, cx: &mut Context<Self>) -> Div {
        let pane = self.current();
        let path = pane.read(cx).session.path.clone();
        let ready = self
            .side_path(cx)
            .is_some_and(|d| self.shelf_focus || !path.eq_ignore_ascii_case(&d))
            && !pane.read(cx).selected.is_empty();
        let compact = available < 1060. - RAIL_WIDTH;
        if pane.read(cx).source == "bin" {
            return pane
                .update(cx, |b, cx| b.bin_commands(p, cx))
                .child(Self::monitor_button(p, !compact, cx));
        }
        let tools = pane.update(cx, |b, cx| b.ops_toolbar(cx));
        let mut bar = div()
            .flex()
            .flex_shrink_0()
            .h(px(36.))
            .items_center()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .gap_2()
            .px_3()
            .child(tools);
        if self.shelf_focus || (self.tab().split && self.shelf.is_none()) {
            for (i, moving) in [false, true].into_iter().enumerate() {
                let name = if moving {
                    t("移到另一栏", "Move to other pane")
                } else {
                    t("复制到另一栏", "Copy to other pane")
                };
                let sym = if i == 0 {
                    "\u{e8c8}"
                } else if self.shelf_focus || self.tab().use_right {
                    "\u{e72b}"
                } else {
                    "\u{e72a}"
                };
                bar = bar.child(
                    icon_button(if moving { "send-move" } else { "send-copy" }, sym, p)
                        .w_auto()
                        .px_2()
                        .gap_1()
                        .when(!compact && crate::i18n::tag().starts_with("zh"), |d| {
                            d.child(name)
                        })
                        .role(Role::Button)
                        .aria_label(name)
                        .tooltip(view::hint(name, ""))
                        .when(!ready, |d| d.opacity(0.35).cursor_default())
                        .when(ready, |d| {
                            d.on_click(cx.listener(move |s, _, w, cx| s.transfer(moving, w, cx)))
                        }),
                );
            }
        }
        let action_labels =
            available >= 1100. - RAIL_WIDTH && !self.tab().split && !self.shelf_focus;
        let busy = pane.read(cx).ops.active() || pane.read(cx).busy;
        let can_create = !busy && !pane.read(cx).selected.is_empty();
        let can_extract = !busy && pane.read(cx).can_extract();
        bar = bar.child(div().bg(p.edge).h(px(17.)).w(px(1.)));
        for (extract, id, icon, name, shortcut, enabled) in [
            (
                false,
                "pack",
                "\u{e7b8}",
                t("压缩", "Compress"),
                "Ctrl+Shift+Z",
                can_create,
            ),
            (
                true,
                "unpack",
                "\u{e896}",
                t("解压", "Extract"),
                "Ctrl+Shift+E",
                can_extract,
            ),
        ] {
            bar = bar.child(
                view::command_icon(id, icon, p, enabled, false)
                    .role(Role::Button)
                    .aria_label(name)
                    .when(action_labels, |d| d.w_auto().px_2().gap_1().child(name))
                    .tooltip(view::hint(name, shortcut))
                    .when(enabled, |d| {
                        d.on_click(cx.listener(move |s, _, w, cx| {
                            s.current()
                                .update(cx, |b, cx| b.archive_start(extract, w, cx))
                        }))
                    }),
            );
            if !extract {
                bar = bar.child(Self::monitor_button(p, action_labels, cx));
            }
        }
        let hidden = pane.read(cx).session.show_hidden;
        bar.child(div().flex_1())
            .child(
                icon_button(
                    "show-hidden",
                    if hidden { "\u{ed1a}" } else { "\u{e890}" },
                    p,
                )
                .when(hidden, |b| b.bg(p.soft).text_color(p.active))
                .tooltip(view::hint(
                    t("切换隐藏项的显示", "Toggle hidden items"),
                    "Ctrl+H",
                ))
                .on_click(cx.listener(|s, _, w, cx| {
                    s.current().update(cx, |b, cx| {
                        b.session.show_hidden = !b.session.show_hidden;
                        b.refresh_preserving(w, cx);
                        cx.notify();
                    })
                })),
            )
            .child(
                toggle(
                    "split",
                    "\u{e89f}",
                    t("双栏", "Dual pane"),
                    "F9",
                    self.tab().split && self.shelf.is_none(),
                    p,
                )
                .on_click(cx.listener(|s, _, w, cx| s.split(w, cx))),
            )
            .child(
                toggle(
                    "preview",
                    "\u{e8a1}",
                    t("预览", "Preview"),
                    "Alt+P · F8",
                    self.preview_open,
                    p,
                )
                .on_click(cx.listener(|s, _, _, cx| s.toggle_preview(cx))),
            )
    }
    fn frame(
        &self,
        view: &Entity<Browser>,
        sizing: f32,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = view.entity_id();
        let active = self.current().entity_id() == id;
        let (path, icon) = view.read(cx).virtual_location().map_or_else(
            || (view.read(cx).session.path.clone(), "\u{e8b7}"),
            |(name, icon)| (name.to_owned(), icon),
        );
        let parent = Path::new(&path)
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| label(&p.to_string_lossy()));
        let leaf = label(&path);
        if (view.read(cx).pane_width - sizing).abs() > 0.5 {
            view.update(cx, |b, cx| {
                let old = b.columns();
                let anchor = b.visible_cursor();
                b.pane_width = sizing;
                if b.columns() != old
                    && let Some(pos) = anchor
                {
                    b.scroll
                        .scroll_to_item(pos / b.columns(), ScrollStrategy::Nearest);
                }
                cx.notify();
            });
        }
        div()
            .id(("file-pane", id))
            .flex_none()
            .w(px(sizing))
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(move |s, _, w, cx| s.focus_pane(id, w, cx)))
            .when(self.tab().split && self.shelf.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .h(px(30.))
                        .px_3()
                        .items_center()
                        .gap_2()
                        .flex_shrink_0()
                        .bg(if active { p.soft } else { p.panel })
                        .border_b_1()
                        .border_color(p.edge)
                        .text_size(px(12.))
                        .text_color(if active { p.active } else { p.dim })
                        .child(glyph(icon).text_size(px(13.)))
                        .when_some(parent.filter(|_| sizing > 282.), |d, s| {
                            d.child(
                                div()
                                    .max_w(px(sizing * 0.37))
                                    .text_color(p.dim)
                                    .truncate()
                                    .child(s),
                            )
                            .child(glyph("\u{e76c}").text_size(px(9.)).text_color(p.dim))
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(leaf),
                        )
                        .id(("pane-path", id))
                        .tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx)),
                )
            })
            .child(div().flex_1().min_h_0().child(view.clone()))
    }
}
impl Render for Workspace {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.persist(cx);
        let active = self.current();
        let p = Palette::new(active.read(cx).session.dark);
        let width = f32::from(w.viewport_size().width);
        let split = self.tab().split || self.shelf.is_some();
        let compact = self.compact_navigation(width);
        if !compact {
            self.drawer = false;
        }
        let rail = self.rail && !compact;
        let layout =
            self.widths
                .layout(width, rail, self.preview_open, split, self.shelf.is_some());
        let available = width - layout.rail;
        let grips = self.can_resize(cx);
        let mut center = div()
            .flex()
            .flex_col()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(active.update(cx, |b, cx| {
                b.history_origin = layout.rail + 8.;
                b.address_width =
                    (available - if width >= 850. { 238. } else { 214. } - b.filter_width())
                        .max(75.);
                b.toolbar(p, w, cx)
            }))
            .child(self.commands(p, available, cx));
        let mut body = div().relative().min_h_0().flex_1().flex().child(self.frame(
            if self.shelf.is_some() {
                &self.tab().current().view
            } else {
                &self.tab().left.view
            },
            layout.left,
            p,
            cx,
        ));
        if let Some(right) = self.shelf.as_ref().or(self.tab().right.as_ref())
            && split
        {
            body = body
                .child(div().flex_none().w(px(1.)).bg(p.edge).h_full())
                .child(self.frame(&right.view, layout.right, p, cx));
        }
        if self.preview_open {
            body = body.child(
                div()
                    .flex_shrink_0()
                    .border_l_1()
                    .border_color(p.edge)
                    .min_w_0()
                    .min_h_0()
                    .w(px(layout.preview))
                    .h_full()
                    .child(self.preview.clone()),
            );
        }
        if grips && split {
            let edge = if self.shelf.is_some() {
                resizer::Edge::Shelf
            } else {
                resizer::Edge::Split
            };
            body = body.child(self.grip(edge, layout.left, p, cx));
        }
        if grips && self.preview_open {
            body = body.child(self.grip(resizer::Edge::Preview, available - layout.preview, p, cx));
        }
        center = center.child(body);
        if !self.status.is_empty() {
            center = center.child(
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(13.))
                    .text_color(p.danger)
                    .child(self.status.clone()),
            );
        }
        let mut root = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .relative()
            .bg(p.bg)
            .when(rail, |d| d.child(self.navigation(layout.rail, p, cx)))
            .child(center)
            .when(rail && grips, |d| {
                d.child(self.grip(resizer::Edge::Rail, layout.rail, p, cx))
            });
        if self.drawer && compact && !self.locked(cx) {
            root = root.child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .id("drawer")
                    .occlude()
                    .bg(rgba(0x00000044))
                    .on_click(cx.listener(|s, _, _, cx| {
                        cx.stop_propagation();
                        s.drawer = false;
                        cx.notify();
                    }))
                    .child(self.navigation(RAIL_WIDTH, p, cx)),
            );
        }
        // Deferred pane notifications would paint over the task center or
        // settings. The task center reports each result itself.
        if !self.task_panel
            && self.settings.is_none()
            && self.viewer.is_none()
            && self.services.is_none()
            && let Some(overlay) = active.update(cx, |b, cx| {
                b.journal_overlay(w, cx)
                    .or_else(|| b.bulk_overlay(w, cx))
                    .or_else(|| b.archive_overlay(w, cx))
                    .or_else(|| b.bin_overlay(cx))
                    .or_else(|| b.ops_overlay(w, cx))
            })
        {
            root = root.child(overlay);
        } else if !self.task_panel
            && self.settings.is_none()
            && self.viewer.is_none()
            && self.services.is_none()
            && !self.drawer
            && self.tab_menu.is_none()
            && !self.locked(cx)
            && !active.read(cx).ops.active()
            && !cx.has_active_drag()
        {
            if let Some(card) = self
                .center
                .update(cx, |center, cx| center.floating(w, p, cx))
            {
                root = root.child(card);
            } else if self.update_notice != whats_new::Notice::Hidden {
                root = root.child(self.upgrade_card(p, cx));
            }
        }
        let mut root = active.update(cx, |b, cx| b.with_modals(root, p, cx));
        if let Some(viewer) = &self.viewer {
            root = root.child(viewer.clone());
        }
        if self.task_panel {
            root = root.child(self.center.clone());
        }
        if let Some(settings) = &self.settings {
            root = root.child(settings.clone());
        }
        if let Some(panel) = &self.services {
            root = root.child(panel.clone());
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .font(appearance::interface_font())
            .text_color(p.ink)
            .text_size(px(appearance::BODY))
            .line_height(px(appearance::LINE))
            .bg(p.bg)
            .capture_key_down(cx.listener(Self::keyboard))
            .capture_any_mouse_down(cx.listener(|s, e: &MouseDownEvent, w, cx| {
                drag_out::reset_stale_press(e, w, cx);
                if matches!(e.button, MouseButton::Navigate(_)) {
                    // Stop before a menu's outside-click handler can dismiss it.
                    w.prevent_default();
                    if s.settings.is_some()
                        || s.services.is_some()
                        || s.viewer.is_some()
                        || s.task_panel
                        || s.drawer
                        || s.tab_menu.is_some()
                        || s.locked(cx)
                        || s.current().read(cx).marquee.is_some()
                        || cx.has_active_drag()
                    {
                        cx.stop_propagation();
                    }
                }
            }))
            .on_any_mouse_down(cx.listener(|s, e: &MouseDownEvent, w, cx| {
                if matches!(e.button, MouseButton::Navigate(_)) {
                    // Pane capture has now focused the side under the pointer.
                    s.current().update(cx, |b, cx| b.mouse_history(e, w, cx));
                }
            }))
            .when(!w.is_fullscreen(), |d| d.child(self.caption(p, w, cx)))
            .child(root)
            .children(self.render_tab_menu(p, cx))
    }
}
