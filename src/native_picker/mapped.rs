//! Independent GPUI view of desktop folder mappings. Reuse the desktop
//! configuration read-only. Browsing a subfolder, switching tabs, adding a
//! temporary path and closing the trial never rearrange the resident desktop.
mod actions;
mod art;
mod data;
mod drag;
mod panel;
use super::{
    inspector::Inspector,
    tasks,
    view::{Palette, action, bytes, glyph, icon_button},
    watch::DirectoryWatch,
    *,
};
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};
use std::collections::HashSet;

#[derive(Clone, PartialEq)]
struct Item {
    path: String,
    name: String,
    title: String,
    dir: bool,
    size: u64,
    modified: i64,
    attrs: u32,
}
impl Item {
    fn row(&self) -> Row {
        Row {
            path: self.path.clone(),
            dir: self.dir,
            name: self.name.clone(),
            modified: super::data::ModifiedTime::from_ms(Some(self.modified)),
            bytes: self.size,
            size_known: !self.dir,
            shelf: None,
        }
    }
}

#[derive(Default)]
struct State {
    selected: BTreeSet<String>,
    anchor: Option<String>,
    cursor: Option<String>,
    filter: String,
    scroll: UniformListScrollHandle,
}
struct Group {
    id: String,
    title: String,
    root: String,
    path: String,
    items: Vec<Item>,
    saved: bool,
    seen: bool,
    busy: bool,
    dirty: bool,
    revision: u64,
    issue: String,
    state: State,
    parents: Vec<(String, State)>,
}
impl Group {
    fn temporary(root: String) -> Self {
        Self {
            id: format!("local:{}", files::path_key(Path::new(&root))),
            title: data::label(&root),
            path: root.clone(),
            root,
            items: vec![],
            saved: false,
            seen: false,
            busy: false,
            dirty: false,
            revision: 0,
            issue: String::new(),
            state: State::default(),
            parents: vec![],
        }
    }
}
struct Set<G = Group> {
    id: String,
    title: String,
    active: usize,
    groups: Vec<G>,
    mode: u8,
}
struct Preview {
    view: Entity<Inspector>,
    sequence: Vec<usize>,
    first: usize,
    pos: usize,
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Menu {
    Sets,
    Options,
    Item,
    Background,
}

struct Board {
    roots: Vec<String>,
    storage: PathBuf,
    dark: bool,
    autoplay: bool,
    tips: bool,
    sets: Vec<Set>,
    current: usize,
    groups: Vec<Group>,
    active: usize,
    mode: u8,
    selected: BTreeSet<String>,
    shown: Vec<usize>,
    focus: FocusHandle,
    query: Entity<InputState>,
    address: Entity<InputState>,
    editing: bool,
    address_ticket: u64,
    art: art::Art,
    drag: drag::State,
    watch: DirectoryWatch,
    tab_scroll: ScrollHandle,
    columns: usize,
    menu: Option<(Menu, Point<Pixels>)>,
    preview: Option<Preview>,
    tasks: Entity<tasks::Center>,
    tasks_open: bool,
    error: String,
    notice: String,
    notice_id: u64,
    adding: bool,
    starting: bool,
}
pub(crate) fn trial(roots: &[String], id: Option<&str>) -> Result<Value, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.arg("--gpui");
    if let Some(id) = id.filter(|id| !id.is_empty() && id.len() < 512) {
        cmd.arg(format!("--mappings={id}"));
    } else {
        cmd.arg("--mappings");
    }
    for root in roots {
        cmd.arg("--index-root").arg(root);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(Value::Null)
}

fn explicit(args: &[String]) -> bool {
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--index-root" => {
                it.next();
            }
            "--maximized" => {}
            _ if arg.starts_with("--index-root=") => {}
            _ => return true,
        }
    }
    false
}
pub(super) fn launch(args: Vec<String>, selected: Option<String>) -> Result<(), String> {
    let _guard = crate::uninstall::Guard::desktop()?;
    let has_paths = explicit(&args);
    let launch = launch::parse(args)?;
    let mut paths = vec![];
    if has_paths {
        for tab in launch.tabs {
            if tab.preview || !tab.selection.is_empty() {
                return Err(t("请选择有效的文件夹。", "Choose an existing folder.").into());
            }
            paths.push(tab.folder);
        }
    }
    let roots = launch.roots;
    let mut storage = crate::get_profile().join("Rust");
    if !roots.is_empty() {
        storage = storage.join("Scopes").join(crate::scope_key(&roots));
    }
    std::fs::create_dir_all(&storage).map_err(|e| e.to_string())?;
    crate::shelf::set_storage(&storage);
    files::set_copy_storage(&storage);
    let (prefs, _) = Preferences::new(storage.clone(), true).load();
    let p = &prefs["prefs"];
    crate::i18n::select(p["language"].as_str().unwrap_or(crate::i18n::FOLLOW_SYSTEM));
    let options = settings::Options::read(p);
    gpui_platform::application().run(move |cx| {
        gpui_component::init(cx);
        keys::install(options.shortcuts.clone(), cx);
        let dark = options.dark(cx);
        crate::native_picker::appearance::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            None,
            cx,
        );
        let bounds = Bounds::centered(None, size(px(960.), px(600.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(if launch.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            }),
            window_min_size: Some(size(px(590.), px(390.))),
            titlebar: Some(TitlebarOptions {
                title: Some(t("原生映射窗口", "Native folder board").into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit()
            }
        })
        .detach();
        let open = cx.open_window(opts, move |w, cx| {
            let board = cx.new(|cx| {
                let mut b = Board::new(storage, roots, dark, &options, w, cx);
                b.load(paths, selected, w, cx);
                if options.follows_system() {
                    cx.observe_window_appearance(w, move |b, w, cx| {
                        let dark = options.dark(cx);
                        if b.dark == dark {
                            return;
                        }
                        b.dark = dark;
                        crate::native_picker::appearance::change(
                            if dark {
                                ThemeMode::Dark
                            } else {
                                ThemeMode::Light
                            },
                            Some(w),
                            cx,
                        );
                        if let Some(preview) = &b.preview {
                            preview.view.update(cx, |v, cx| v.set_dark(dark, cx));
                        }
                        cx.notify();
                    })
                    .detach();
                }
                b
            });
            let guard = board.downgrade();
            w.on_window_should_close(cx, move |w, cx| {
                guard
                    .update(cx, |b, cx| {
                        if b.tasks.read(cx).busy() {
                            b.open_tasks(true, w, cx);
                            false
                        } else {
                            !b.adding
                        }
                    })
                    .unwrap_or(true)
            });
            cx.new(|cx| Root::new(board, w, cx))
        });
        cx.spawn(async move |cx| match open.await {
            Ok(_) => cx.update(|cx| cx.activate(true)),
            Err(e) => {
                eprintln!("{e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    Ok(())
}

impl Board {
    fn new(
        storage: PathBuf,
        roots: Vec<String>,
        dark: bool,
        options: &settings::Options,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(w, cx).placeholder(t("筛选名称", "Filter names")));
        let address = cx.new(|cx| InputState::new(w, cx));
        cx.subscribe_in(
            &address,
            w,
            |s, field, event: &InputEvent, w, cx| match event {
                InputEvent::PressEnter { .. } if s.editing => {
                    s.submit_location(field.read(cx).value().to_string(), w, cx)
                }
                InputEvent::Blur if s.editing => {
                    s.editing = false;
                    s.address_ticket += 1;
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        cx.subscribe_in(&query, w, |b, q, event: &InputEvent, w, cx| match event {
            InputEvent::Change => {
                b.apply_query(q.read(cx).value().to_string(), cx);
            }
            InputEvent::PressEnter { .. } => {
                b.focus.focus(w, cx);
                if !b.shown.is_empty() {
                    b.select_pos(0, false, false, cx);
                }
            }
            _ => {}
        })
        .detach();
        // The standalone mapping trial has no journal of its own.
        let tasks = cx.new(|cx| tasks::Center::new(dark, false, cx));
        cx.observe(&tasks, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&tasks, w, |s, _, event: &tasks::Event, w, cx| {
            match event {
                tasks::Event::Attention => s.open_tasks(false, w, cx),
                tasks::Event::Close => s.close_tasks(w, cx),
                tasks::Event::ReviewCopy(_) => {}
                tasks::Event::Completed { message, warn, .. } => {
                    if *warn {
                        s.error = message.clone()
                    } else {
                        s.say(message.clone(), cx);
                    }
                    for g in &mut s.groups {
                        g.dirty = true;
                    }
                    s.load_group(s.active, cx);
                }
                tasks::Event::Location(path, _) => {
                    s.close_tasks(w, cx);
                    if let Err(e) = spawn_window(path, &s.roots, true) {
                        s.error = e;
                    }
                }
            }
            cx.notify();
        })
        .detach();
        cx.on_release(|s, cx| s.art.clear(cx)).detach();
        cx.observe_window_activation(w, |s, w, cx| {
            if !w.is_window_active() && s.menu.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        Self {
            storage,
            roots,
            dark,
            autoplay: options.autoplay,
            tips: options.tips,
            sets: vec![],
            current: 0,
            groups: vec![],
            active: 0,
            mode: 0,
            selected: BTreeSet::new(),
            shown: vec![],
            query,
            address,
            editing: false,
            address_ticket: 0,
            focus,
            art: Default::default(),
            drag: Default::default(),
            watch: DirectoryWatch::for_view(w, cx, |s, changes, w, cx| {
                if s.groups.get(s.active).is_some_and(|g| {
                    changes.contains_key(&crate::files::path_key(std::path::Path::new(&g.path)))
                }) {
                    s.watch_refresh(w, cx);
                }
            }),
            tab_scroll: ScrollHandle::new(),
            columns: 1,
            menu: None,
            preview: None,
            tasks,
            tasks_open: false,
            error: String::new(),
            notice: String::new(),
            notice_id: 0,
            adding: false,
            starting: true,
        }
    }
    fn load(
        &mut self,
        paths: Vec<String>,
        id: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let storage = self.storage.clone();
        let roots = self.roots.clone();
        let list = cx.background_spawn(async move { data::definitions(&storage, &roots, paths) });
        cx.spawn_in(w, async move |this, cx| {
            let result = list.await;
            let _ = this.update_in(cx, |b, w, cx| {
                b.starting = false;
                match result {
                    Ok(sets) => b.sets = sets.into_iter().map(data::bind).collect(),
                    Err(e) => b.error = e,
                }
                if b.sets.is_empty() {
                    b.sets.push(Set {
                        id: String::new(),
                        title: t("临时映射", "Temporary board").to_owned(),
                        groups: vec![],
                        active: 0,
                        mode: 0,
                    });
                }
                let index = b
                    .sets
                    .iter()
                    .position(|set| Some(&set.id) == id.as_ref())
                    .unwrap_or(0);
                b.current = index;
                let set = &mut b.sets[index];
                b.groups = std::mem::take(&mut set.groups);
                b.mode = set.mode;
                b.active = set.active;
                if !b.groups.is_empty() {
                    b.activate(w, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn switch_set(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if index >= self.sets.len() || index == self.current {
            cx.notify();
            return;
        }
        self.remember();
        let previous = &mut self.sets[self.current];
        previous.groups = std::mem::take(&mut self.groups);
        for g in &mut previous.groups {
            // Keep selection and scroll anchors, release inactive listings.
            g.revision += 1;
            g.busy = false;
            g.seen = false;
            g.items = vec![];
        }
        previous.active = self.active;
        previous.mode = self.mode;
        let next = &mut self.sets[index];
        self.current = index;
        self.groups = std::mem::take(&mut next.groups);
        self.active = next.active;
        self.mode = next.mode;
        self.tab_scroll = ScrollHandle::new();
        self.activate(w, cx);
    }
    fn remember(&mut self) {
        if let Some(g) = self.groups.get_mut(self.active) {
            g.state.selected = std::mem::take(&mut self.selected);
        }
    }
    fn switch(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if index >= self.groups.len() {
            return;
        }
        self.menu = None;
        if self.active != index {
            self.remember();
            self.active = index;
            self.activate(w, cx);
        } else {
            self.focus.focus(w, cx);
            cx.notify();
        }
    }
    fn activate(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.groups.get_mut(self.active) else {
            return;
        };
        self.editing = false;
        self.address_ticket += 1;
        self.selected = std::mem::take(&mut g.state.selected);
        self.error.clear();
        self.notice.clear();
        self.focus.focus(w, cx);
        w.set_window_title(&format!(
            "{}  ·  {}",
            g.path,
            t("原生映射窗口", "Native folder board")
        ));
        self.query
            .update(cx, |q, cx| q.set_value(g.state.filter.clone(), w, cx));
        self.watch.set(vec![g.path.clone()]);
        self.filter();
        self.tab_scroll.scroll_to_item(self.active);
        self.prime(cx);
        self.load_group(self.active, cx);
        let count = self.groups.len();
        for n in self.neighbours() {
            if count > 1 && (!self.groups[n].seen || self.groups[n].dirty) {
                self.load_group(n, cx);
            }
        }
        cx.notify();
    }
    fn neighbours(&self) -> Vec<usize> {
        let n = self.groups.len();
        if n < 2 {
            return vec![];
        }
        let mut v = vec![(self.active + 1) % n];
        if n > 2 {
            v.push((self.active + n - 1) % n);
        }
        v
    }
    fn prime(&self, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get(self.active) {
            self.art.prime(&g.items, false, cx);
        }
        for idx in self.neighbours() {
            self.art.prime(&self.groups[idx].items, true, cx);
        }
    }
    fn watch_refresh(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get_mut(self.active) {
            g.dirty = true;
        }
        if self.preview.is_none() {
            self.load_group(self.active, cx);
        }
    }
    fn load_group(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(group) = self.groups.get_mut(index) else {
            return;
        };
        if group.busy {
            return;
        }
        if index == self.active && self.preview.is_some() {
            group.dirty = true;
            return;
        }
        group.revision += 1;
        group.busy = true;
        group.dirty = false;
        let ticket = group.revision;
        let id = group.id.clone();
        let current = self.current;
        let (storage, roots) = (self.storage.clone(), self.roots.clone());
        let (root, path) = (group.root.clone(), group.path.clone());
        let saved = group.saved.then(|| id.clone());
        let work =
            cx.background_spawn(async move { data::entries(storage, roots, saved, root, path) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |b, cx| {
                if b.current != current {
                    return;
                }
                let Some(g) = b
                    .groups
                    .get_mut(index)
                    .filter(|g| g.id == id && g.revision == ticket)
                else {
                    return;
                };
                g.busy = false;
                if index == b.active && b.preview.is_some() {
                    g.dirty = true;
                    return;
                }
                let was_loaded = g.seen;
                g.seen = true;
                let changed = match result {
                    Ok(rows) => {
                        let changed = !was_loaded || !g.issue.is_empty() || g.items != rows;
                        g.issue.clear();
                        if changed {
                            g.items = rows;
                        }
                        changed
                    }
                    Err(e) => {
                        g.items.clear();
                        g.issue = e;
                        true
                    }
                };
                let refresh = g.dirty && index == b.active;
                if changed {
                    if b.active == index {
                        b.filter();
                        b.prime(cx);
                    } else if b.neighbours().contains(&index) {
                        b.art.prime(&b.groups[index].items, true, cx);
                    }
                }
                if refresh {
                    b.load_group(index, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn apply_query(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get_mut(self.active)
            && g.state.filter != text
        {
            g.state.filter = text;
            g.state.scroll = UniformListScrollHandle::new();
            g.state.anchor = None;
            g.state.cursor = None;
            self.selected.clear();
            self.filter();
            cx.notify();
        }
    }
    fn filter(&mut self) {
        let Some(g) = self.groups.get_mut(self.active) else {
            self.shown.clear();
            return;
        };
        self.shown = data::matching(&g.items, &g.state.filter);
        if !g.seen {
            return;
        }
        let live: HashSet<_> = self
            .shown
            .iter()
            .map(|i| g.items[*i].path.as_str())
            .collect();
        self.selected.retain(|s| live.contains(s.as_str()));
        if g.state.cursor.as_deref().is_some_and(|x| !live.contains(x)) {
            g.state.cursor = None;
        }
        if g.state.anchor.as_deref().is_some_and(|x| !live.contains(x)) {
            g.state.anchor = None;
        }
    }
}
