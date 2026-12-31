//! GPUI host shared by the modal picker and the opt-in browser.
//! File operations, shell icons, indexed search and validation stay in Rust.
mod address;
mod archives;
mod bulk;
mod chosen;
mod data;
pub(crate) mod desktop_peek;
pub(crate) mod desktop_prompt;
mod drag_out;
mod favorites;
mod filters;
mod folder_dialog;
pub(crate) mod folder_sizes;
mod history_menu;
mod icons;
mod inspector;
mod interaction;
mod journal;
mod keys;
mod mapped;
mod marquee;
mod name_filter;
pub(crate) use mapped::trial as mapping_trial;
mod appearance;
pub(crate) mod media;
mod ops;
mod picker_basket;
mod picker_media;
mod picker_selection;
mod placement;
#[cfg(test)]
pub(crate) fn test_picker_frame(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<[i32; 4]> {
    placement::Target::test_frame(hwnd)
}
mod progress;
mod quick_view;
mod recent_items;
mod row_metrics;
mod save_places;
mod selection;
mod services;
mod settings;
mod shelf_panel;
mod sources;
mod startup;
mod system_settings;
mod tasks;
mod tiles;
mod transfers;
mod trash;
mod view;
mod watch;
mod whats_new;
mod windows_places;
mod worker;
mod workspace;
use crate::{files, i18n::t, launch, picker, picker::Picker, preferences::Preferences};
use data::Row;
use gpui::{prelude::*, *};
use gpui_component::{
    Root, Theme, ThemeMode,
    input::{Input, InputEvent, InputState},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, OnceLock},
    time::Duration,
};
pub(crate) use view::{bytes as format_file_bytes, item_tip_fields};
pub(crate) use worker::serve as serve_picker;

fn spawn_window(path: &str, roots: &[String], native: bool) -> Result<(), String> {
    spawn_target(path, roots, native, false)
}

fn spawn_target(path: &str, roots: &[String], native: bool, select: bool) -> Result<(), String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    if native {
        cmd.arg("--gpui");
    }
    cmd.arg(if select { "--select" } else { "--open" })
        .arg(path);
    for root in roots {
        cmd.arg("--index-root").arg(root);
    }
    cmd.env_remove("FILESKIFF_DIALOG_ORIGIN")
        .env_remove("FILESKIFF_DIALOG_RETURN")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Browse,
    File,
    Folder,
    Save,
}
impl Mode {
    fn title(self) -> &'static str {
        match self {
            Self::File => t("打开文件", "Open file"),
            Self::Folder => t("选择文件夹", "Select folder"),
            Self::Save => t("另存为", "Save as"),
            Self::Browse => "FileSkiff",
        }
    }
}
#[derive(Clone)]
struct Session {
    mode: Mode,
    recipient: Option<String>,
    picker: Option<Arc<Picker>>,
    config: Value,
    storage: PathBuf,
    roots: Vec<String>,
    path: String,
    reveal: Vec<String>,
    preview: bool,
    show_hidden: bool,
    options: settings::Options,
    dark: bool,
    maximized: bool,
}

impl Session {
    fn picker(&self) -> &Picker {
        self.picker.as_deref().expect("picker session")
    }
}
pub(crate) fn launch_browser(input: impl IntoIterator<Item = String>) -> Result<(), String> {
    let mut args = input.into_iter().peekable();
    if let Some(mode) = args.next_if(|arg| arg == "--mappings" || arg.starts_with("--mappings=")) {
        let id = mode.split_once('=').map(|(_, id)| id.to_string());
        return mapped::launch(args.collect(), id);
    }
    let desktop_entry = args.next_if(|arg| arg == "--desktop-entry").is_some();
    let bin = args.next_if(|arg| arg == "--desktop-bin").is_some();
    let split = args.next_if(|arg| arg == "--split").is_some();
    run_window(
        launch::parse(args)?,
        None,
        LaunchMode {
            desktop_entry,
            split,
            bin,
            ..Default::default()
        },
    )
}
pub(crate) fn run(args: launch::Launch, picker: Option<Arc<Picker>>) -> Result<(), String> {
    run_window(args, picker, LaunchMode::default())
}

#[derive(Default)]
struct LaunchMode {
    desktop_entry: bool,
    incoming: Option<crate::automation::Incoming>,
    managed_hash: Option<String>,
    split: bool,
    bin: bool,
    monitor: bool,
}

pub(crate) fn workspace(
    args: launch::Launch,
    incoming: Option<crate::automation::Incoming>,
    managed_hash: Option<String>,
    monitor: bool,
) -> Result<(), String> {
    let split = incoming.as_ref().is_some_and(|r| r.split);
    let bin = incoming.as_ref().is_some_and(|r| r.recycle_bin);
    let desktop_entry = incoming.as_ref().is_some_and(|r| r.from_desktop);
    run_window(
        args,
        None,
        LaunchMode {
            desktop_entry,
            incoming,
            managed_hash,
            split,
            bin,
            monitor,
        },
    )
}

fn run_window(
    args: launch::Launch,
    picker: Option<Arc<Picker>>,
    launch_mode: LaunchMode,
) -> Result<(), String> {
    let LaunchMode {
        desktop_entry,
        incoming,
        managed_hash,
        split,
        bin,
        monitor,
    } = launch_mode;
    let background = incoming.as_ref().is_some_and(|r| r.background);
    let interactive = picker.is_none() && args.roots.is_empty();
    let explicit = !args.tabs.is_empty() || incoming.is_some() || bin || monitor || split;
    let launcher = if interactive {
        crate::path_entry::follow_quicker_update();
        let _ = crate::taskbar_shell::set_process_id();
        crate::packages::desktop::launcher(managed_hash.as_deref())
    } else {
        None
    };
    let _guard = crate::uninstall::Guard::desktop()?;
    if picker.is_some() && (args.tabs.len() > 1 || args.tabs.iter().any(|tab| tab.preview)) {
        return Err(t(
            "原生窗口每次打开一个目录。",
            "Open one directory at a time in the native window.",
        )
        .into());
    }
    let mut storage = crate::get_profile().join("Rust");
    if !args.roots.is_empty() {
        storage = storage.join("Scopes").join(crate::scope_key(&args.roots));
    }
    std::fs::create_dir_all(&storage).map_err(|e| e.to_string())?;
    crate::shelf::set_storage(&storage);
    if picker.is_none() {
        files::set_copy_storage(&storage);
    }
    let prefs = Preferences::new(storage.clone(), true);
    let theme = prefs.initial_theme();
    let (old, profile_error) = prefs.load();
    let prefs = &old["prefs"];
    crate::i18n::select(
        prefs["language"]
            .as_str()
            .unwrap_or(crate::i18n::FOLLOW_SYSTEM),
    );
    let config = if let Some(p) = &picker {
        p.config()
    } else {
        let normal = !explicit && profile_error.is_none();
        json!({"desktopBin":bin, "monitor":monitor,
            "existingInstall":!old.is_null() && prefs["setupPending"]!=true,
            "showWelcome":normal && (old.is_null() || prefs["setupPending"]==true),
            "waitForLauncher":interactive && managed_hash.is_some(),
            "profileError": profile_error,
            "session":normal,
            "sidebarHidden":prefs["sidebarHidden"]==true})
    };
    let mode = match config["mode"].as_str() {
        Some("file") => Mode::File,
        Some("save") => Mode::Save,
        Some("folder") => Mode::Folder,
        _ => Mode::Browse,
    };
    let restored = if config["session"] == true && prefs["restoreTabs"] != false {
        workspace::restored_tabs(&old, &args.roots)
    } else {
        Vec::new()
    };
    let mut targets = args.tabs.into_iter();
    let first = targets.next().unwrap_or_default();
    let extra = targets.collect::<Vec<_>>();
    let mut path = first.folder;
    let downloads = mode != Mode::File && config["source"] == "downloads";
    if downloads && let Some(dir) = data::downloads(&storage, &args.roots) {
        path = dir;
    }
    if path.is_empty() {
        path = args
            .roots
            .first()
            .cloned()
            .or_else(|| {
                files::locations()
                    .into_iter()
                    .find(|p| p.kind == "desktop")
                    .map(|p| p.path)
            })
            .or_else(|| std::env::var("USERPROFILE").ok())
            .unwrap_or_else(|| "C:\\".into());
    }
    let direct = mode != Mode::Browse && config["directDialog"] == true;
    // The managed Quicker launcher historically adds --maximized. Treat it
    // as a first-run default, unlike a third-party caller's explicit request.
    let force_max = args.maximized && managed_hash.is_none();
    let prefer_max = desktop_entry || (managed_hash.is_some() && args.maximized);
    let saved = startup::Placement::read(&old["windowPlacement"]);
    let recipient = direct.then(|| placement::recipient(config["dialogApp"].as_str()));
    let session = Session {
        picker,
        mode,
        recipient,
        config,
        path,
        storage,
        roots: args.roots,
        reveal: first.selection,
        preview: first.preview,
        show_hidden: prefs["showHidden"] == true,
        options: settings::Options::read(prefs),
        dark: matches!(theme, Some(tao::window::Theme::Dark)),
        maximized: force_max,
    };
    let maintenance = interactive.then(|| {
        let standby =
            crate::background::Profile::new(session.storage.clone(), vec![], launcher.clone());
        (managed_hash, launcher.clone(), standby)
    });
    let title = if let Some(app) = session.recipient.as_ref() {
        format!("{}  ·  {}  ·  FileSkiff", mode.title(), app)
    } else if mode == Mode::Browse {
        crate::module_status::browser_title(&session.path)
    } else {
        format!("{}  ·  FileSkiff", mode.title())
    };
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        keys::install(session.options.shortcuts.clone(), cx);
        let dark = session.dark
            || (theme.is_none()
                && matches!(
                    cx.window_appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                ));
        crate::native_picker::appearance::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            None,
            cx,
        );
        let mut session = session;
        session.dark = dark;
        let target = direct.then(|| {
            crate::background::Pairing::legacy()
                .and_then(placement::Target::capture)
                .unwrap_or_else(|| picker::return_native())
        });
        if !direct
            && mode != Mode::Browse
            && crate::background::Pairing::legacy().is_some_and(|p| !p.verify())
        {
            picker::cancel();
        }
        let (display_id, bounds) = if mode == Mode::Browse {
            startup::plan(
                cx,
                session.options.startup_window,
                saved,
                force_max,
                prefer_max,
            )
        } else {
            let (display, bounds) = target.as_ref().map_or_else(
                || placement::standalone(cx, size(px(956.), px(618.))),
                |host| (Some(host.display), host.bounds()),
            );
            (
                display,
                if session.maximized {
                    WindowBounds::Maximized(bounds)
                } else {
                    WindowBounds::Windowed(bounds)
                },
            )
        };
        let options = WindowOptions {
            display_id,
            // Paint the first frame before exposing the replacement. Never
            // attach it to the host or disable the host's modal dialog.
            show: !direct,
            focus: !direct && !background,
            is_minimizable: !direct,
            is_resizable: !direct,
            is_movable: !direct,
            window_bounds: Some(bounds),
            window_min_size: Some(size(px(700.), px(440.))),
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                // Browse draws its tabs and system buttons in a single caption.
                // Modal pickers keep their Windows-owned non-client area.
                appears_transparent: mode == Mode::Browse,
                ..Default::default()
            }),
            ..Default::default()
        };
        let presented = std::rc::Rc::new(std::cell::Cell::new(false));
        let closing = presented.clone();
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() {
                if direct {
                    // An unexpected teardown isn't a user cancellation.
                    picker::return_native();
                }
                if mode == Mode::Browse {
                    files::compare::cancel_active();
                    files::cancel_copies();
                    services::shutdown();
                }
                cx.quit();
            }
        })
        .detach();
        let (resumed, ready) = async_channel::bounded::<()>(1);
        let open = cx.open_window(options, move |window, cx| {
            if mode == Mode::Browse {
                if let Some(path) = launcher.as_deref()
                    && let Some(h) = placement::hwnd(window)
                {
                    let _ = crate::taskbar_shell::configure_window(h, path);
                }
                let exit_profile = crate::background::Profile::new(
                    session.storage.clone(),
                    session.roots.clone(),
                    launcher,
                );
                let view = cx.new(|cx| {
                    workspace::Workspace::new(session, extra, split, incoming, restored, window, cx)
                });
                if interactive {
                    let workspace = view.downgrade();
                    cx.spawn(async move |cx| {
                        // A managed first launch writes its receipt after the
                        // window opens. Query integrations only after that write.
                        // Also release the guide if the worker couldn't start.
                        let _ = ready.recv().await;
                        let _ = workspace.update(cx, |s, cx| s.launcher_ready(cx));
                    })
                    .detach();
                }
                let guard = view.downgrade();
                window.on_window_should_close(cx, move |w, cx| {
                    let ok = guard
                        .update(cx, |workspace, cx| workspace.can_close(w, cx))
                        .unwrap_or(true);
                    if !ok {
                        exit_profile.cancel_exit();
                    } else if let Some(h) = placement::hwnd(w) {
                        crate::taskbar_shell::clear_window(h);
                    }
                    ok
                });
                cx.new(|cx| Root::new(view, window, cx))
            } else {
                // WM_CLOSE (title-bar X, Alt+F4) must take the same path as
                // Escape while this HWND still has foreground permission.
                window.on_window_should_close(cx, move |_, _| {
                    if direct && !closing.get() {
                        picker::return_native();
                    }
                    picker::request_cancel();
                    false
                });
                if !direct && !session.maximized {
                    placement::center_new_window(window);
                }
                let view = cx.new(|cx| Browser::new(session, InitialRead::Now, window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            }
        });
        cx.spawn(async move |cx| match open.await {
            Err(_) if direct => picker::return_native(),
            Err(err) if mode != Mode::Browse => picker::fail("launch_failed", &err.to_string()),
            Err(err) => {
                eprintln!("{err}");
                cx.update(|cx| cx.quit());
            }
            Ok(handle) => {
                if let Some(host) = target {
                    let child = handle
                        .update(cx, |_, window, _| placement::hwnd(window))
                        .ok()
                        .flatten();
                    if !child.is_some_and(|h| {
                        crate::background::Pairing::legacy().is_some_and(|p| host.present(h, p))
                    }) {
                        picker::return_native();
                    }
                    presented.set(true);
                } else if !background {
                    cx.update(|cx| cx.activate(true));
                }
                if let Some((hash, launcher, standby)) = maintenance {
                    let _ = std::thread::Builder::new()
                        .name("fileskiff-after-start".into())
                        .spawn(move || {
                            let sweep = crate::packages::desktop::maintenance(hash, launcher);
                            standby.resume();
                            let _ = resumed.try_send(());
                            if let Some(check) = sweep {
                                check();
                            }
                            crate::update::cleanup_previous();
                        });
                }
            }
        })
        .detach();
    });
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Time,
    Type,
    Size,
}

#[derive(Clone)]
struct Visit {
    search: filters::Query,
    path: String,
    source: String,
    filter: String,
    selection: Vec<String>,
    position: selection::Position,
}

enum PaneEvent {
    Shelf,
    ShelfSource(String),
    ShelfUpdated(bool),
    ShelfFolder(String, Option<String>),
    Preview,
    RefreshPreview(String),
    OpenTab(String),
    PlaceMenu(String, Point<Pixels>),
    LocateTab(String),
    Services(bool),
    Refresh,
    Reveal(Vec<String>),
    Activate,
}
impl EventEmitter<PaneEvent> for Browser {}

// Explicit launches and external file selections are always eager. Only
// panes restored from a saved workspace can be idle until first activation.
#[derive(Clone, Copy, PartialEq)]
enum InitialRead {
    Now,
    WhenShown,
}

struct Browser {
    chooser: chosen::State,
    batch: picker_basket::State,
    shortcuts: sources::State,
    sizes: folder_sizes::State,
    shelf_panel: shelf_panel::State,
    archives: archives::State,
    bulk: bulk::State,
    journal: journal::State,
    search: filters::Search,
    bin: trash::State,
    recent: recent_items::State,
    marquee: Option<marquee::Band>,
    ops: ops::State,
    favorites: favorites::State,
    win_places: windows_places::View,
    tiles: tiles::Tiles,
    tile_edge: usize,
    pane_width: f32,
    restore_position: Option<selection::Position>,
    refresh_ticket: Option<u64>,
    picker_watch: Option<watch::DirectoryWatch>,
    next_selection: selection::Pending,
    address_width: f32,
    visible: bool,
    deferred: bool,
    opening: std::collections::HashSet<String>,
    reading: bool,
    detached: bool,
    dirty: bool,
    session: Session,
    focus: FocusHandle,
    location: Entity<InputState>,
    address: address::resolve::Address,
    listing_owner: Arc<()>,
    filter: Entity<InputState>,
    folder_input: Entity<InputState>,
    creating: bool,
    name: Entity<InputState>,
    // Only the suffix left outside an automatic Save As selection may be
    // replaced. Never normalise repeated extensions in a complete path.
    retained_suffix: std::cell::Cell<Option<String>>,
    scroll: UniformListScrollHandle,
    icons: icons::Icons,
    rows: Vec<Row>,
    shown: Vec<usize>,
    sidebar: Vec<(String, String)>,
    places_watch: Option<Subscription>,
    source: String,
    jump: interaction::TypeJump,
    name_filter: name_filter::Filter,
    focus_only: Option<usize>,
    history_menu: Option<history_menu::HistoryMenu>,
    history_origin: f32,
    back: Vec<Visit>,
    forward: Vec<Visit>,
    sort: Sort,
    reverse: bool,
    shelf_name_order: bool,
    selected: BTreeSet<usize>,
    picker_hidden: picker_selection::Hidden,
    published_selection: selection::PublishedSelection,
    neighbours: Option<selection::Neighbours>,
    cursor: Option<usize>,
    anchor: Option<usize>,
    typed: bool,
    // A row in Recent, Search, Shelf or Tabs can represent another folder.
    // Keep its directory with the name, not with the current list cursor.
    name_parent: Option<PathBuf>,
    error: String,
    omitted: usize,
    busy: bool,
    saving: bool,
    overwrite: Option<Value>,
    generation: u64,
    index: Arc<OnceLock<crate::index::IndexService>>,
}
impl Browser {
    fn new(
        session: Session,
        initial: InitialRead,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_listing(session, initial, None, window, cx)
    }
    fn new_with_listing(
        session: Session,
        initial: InitialRead,
        first: Option<worker::ReadAhead>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let deferred = session.mode == Mode::Browse && initial == InitialRead::WhenShown;
        let focus = cx.focus_handle();
        let location = cx.new(|cx| InputState::new(window, cx).default_value(session.path.clone()));
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(session.config["name"].as_str().unwrap_or("").to_owned())
        });
        let folder_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("文件夹名称", "Folder name")));
        cx.subscribe_in(&folder_input, window, |this, _, ev: &InputEvent, w, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.make_folder(w, cx);
            }
        })
        .detach();
        let source = match session.config["source"].as_str() {
            Some("default") | None => String::new(),
            Some("downloads") if session.mode != Mode::File => String::new(),
            Some(s) => s.to_owned(),
        };
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(Self::filter_title(&source)));
        cx.subscribe_in(
            &location,
            window,
            |this, field, event: &InputEvent, w, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.submit_address(field.read(cx).value().to_string(), w, cx);
                }
                InputEvent::Focus => {
                    if !this.address.editing() {
                        this.address.clear();
                    }
                    cx.notify();
                }
                InputEvent::Change => {
                    this.address.clear();
                    cx.notify();
                }
                InputEvent::Blur => {
                    if this.address.editing() {
                        this.address.clear();
                    }
                    field.update(cx, |f, cx| f.set_value(this.session.path.clone(), w, cx));
                    cx.notify();
                }
            },
        )
        .detach();
        cx.subscribe_in(
            &name,
            window,
            |this, field, event: &InputEvent, w, cx| match event {
                InputEvent::Change => {
                    if let Some(tail) = this.retained_suffix.take()
                        && let Some(picker) = &this.session.picker
                    {
                        let input = field.read(cx);
                        let value = input.value();
                        let caret = input.selected_range();
                        if !input.is_composing()
                            && caret.is_empty()
                            && value.get(caret.end..) == Some(tail.as_str())
                        {
                            let prefix = &value[..caret.end];
                            if picker.save_stem(prefix).end < prefix.len() {
                                // Pasting or typing "new.png" over the selected
                                // stem of "old.jpg" should yield "new.png".
                                let name = prefix.to_owned();
                                field.update(cx, |f, cx| f.replace_all(name, w, cx));
                            } else {
                                this.retained_suffix.set(Some(tail));
                            }
                        }
                    }
                    this.typed = true;
                    this.reset_row_focus();
                    this.session.reveal.clear();
                    this.restore_position = None;
                    this.error.clear();
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.accept(w, cx),
                InputEvent::Blur => this.retained_suffix.set(None),
                InputEvent::Focus => (),
            },
        )
        .detach();
        cx.subscribe_in(
            &filter,
            window,
            |this, field, event: &InputEvent, w, cx| match event {
                InputEvent::Change => {
                    this.user_selection(cx);
                    if this.source == "search" {
                        this.query_edited(w, cx);
                    } else if this.source == "bin" {
                        this.bin_filter(cx);
                    } else if this.multiple_files() {
                        this.filter_picker_files(w, cx);
                    } else if this.session.mode == Mode::Browse
                        && this.source.is_empty()
                        && field.read(cx).value().is_empty()
                        && !this.selected.is_empty()
                    {
                        this.unfilter_preserving_selection(w, cx);
                    } else {
                        this.refilter(w, cx);
                    }
                }
                InputEvent::PressEnter { .. } => {
                    if this.multiple_files() && this.picker_selected_count() != 0 {
                        // A filter commit should not replace a batch with
                        // the first hit. Enter in the list confirms the batch.
                        this.focus.focus(w, cx);
                    } else if !this.shown.is_empty() {
                        this.select(0, false, false, w, cx);
                    } else if this.source == "search" && this.busy {
                        this.search.select_first = true;
                    }
                }
                _ => (),
            },
        )
        .detach();
        let mut app = Self {
            chooser: Default::default(),
            batch: Default::default(),
            shortcuts: Default::default(),
            jump: Default::default(),
            name_filter: Default::default(),
            focus_only: None,
            history_menu: None,
            history_origin: 8.,
            sizes: Default::default(),
            shelf_panel: Default::default(),
            ops: ops::State::new(window, cx),
            bulk: bulk::State::new(window, cx),
            journal: Default::default(),
            archives: archives::State::new(window, cx),
            search: filters::Search::new(window, cx),
            bin: trash::State::new(&session),
            recent: Default::default(),
            marquee: None,
            win_places: Default::default(),
            favorites: favorites::State::new(
                &session.storage,
                &session.roots,
                session.mode == Mode::Browse,
                cx,
            ),
            tile_edge: 0,
            tiles: tiles::Tiles::new(),
            pane_width: 800.,
            restore_position: None,
            refresh_ticket: None,
            picker_watch: None,
            next_selection: selection::Pending::default(),
            address_width: 540.,
            visible: !deferred,
            deferred,
            opening: Default::default(),
            reading: false,
            detached: false,
            dirty: false,
            session,
            focus,
            location,
            address: Default::default(),
            listing_owner: Arc::new(()),
            name,
            retained_suffix: Default::default(),
            filter,
            folder_input,
            creating: false,
            source,
            sidebar: vec![],
            places_watch: None,
            rows: vec![],
            shown: vec![],
            back: vec![],
            forward: vec![],
            scroll: UniformListScrollHandle::new(),
            icons: icons::Icons::new(),
            selected: BTreeSet::new(),
            picker_hidden: Default::default(),
            published_selection: Default::default(),
            neighbours: None,
            cursor: None,
            anchor: None,
            typed: false,
            name_parent: None,
            error: String::new(),
            omitted: 0,
            busy: false,
            saving: false,
            overwrite: None,
            generation: 0,
            sort: Sort::Name,
            reverse: false,
            shelf_name_order: false,
            index: Arc::new(OnceLock::new()),
        };
        app.refresh_explorer_pins(false, cx);
        if app.session.roots.is_empty() {
            cx.observe_window_activation(window, |s, w, cx| {
                if w.is_window_active() {
                    s.refresh_explorer_pins(false, cx);
                }
            })
            .detach();
        }
        if app.session.mode != Mode::Browse {
            app.suggest_selection(cx);
            app.load_picker_sources(cx);
            if app.source == "downloads" {
                app.sort = Sort::Time;
                app.reverse = true;
            }
            app.picker_watch = Some(watch::DirectoryWatch::for_view(
                window,
                cx,
                Self::picker_changes,
            ));
            // A notification can arrive during enumeration, a selection
            // drag or confirmation. Resume from the next state change, with
            // no idle timer. The main workspace already does this for panes.
            cx.observe_in(&cx.entity(), window, |s, _, w, cx| {
                if s.dirty && s.ready_for_refresh() && s.source.is_empty() {
                    s.refresh_preserving(w, cx);
                }
            })
            .detach();
            let (storage, roots) = (app.session.storage.clone(), app.session.roots.clone());
            let places = cx
                .background_executor()
                .spawn(async move { data::sidebar(&storage, &roots) });
            cx.spawn(async move |this, cx| {
                let rows = places.await;
                let _ = this.update(cx, |s, cx| {
                    s.sidebar = rows;
                    cx.notify();
                });
            })
            .detach();
        }
        if deferred {
            return app;
        }
        if app.source == "search" {
            app.focus_input(&app.filter, window, cx);
        } else if app.session.mode == Mode::Save {
            app.focus_input(&app.name, window, cx);
        } else {
            app.focus.focus(window, cx);
        }
        app.load_listing(None, first, window, cx);
        if app.session.mode == Mode::File
            && let Some(name) = app.session.config["name"]
                .as_str()
                .filter(|s| !s.is_empty())
        {
            // The first reload clears the field. Seed it once, so navigating
            // or editing never reintroduces a stale name from the host.
            app.typed = true;
            app.name
                .update(cx, |f, cx| f.set_value(name.to_owned(), window, cx));
            if app.source != "search" {
                app.focus_input(&app.name, window, cx);
            }
        }
        app
    }
    fn columns(&self) -> usize {
        if matches!(self.tile_edge, 0 | 20) {
            1
        } else if self.tile_edge == 16 {
            ((self.pane_width - 12.) / 185.).floor().max(1.) as usize
        } else {
            ((self.pane_width - 12.) / (self.tile_edge as f32 + 62.))
                .floor()
                .max(1.) as usize
        }
    }
    fn change_view(&mut self, edge: usize, cx: &mut Context<Self>) {
        if self.tile_edge == edge {
            return;
        }
        self.cancel_marquee(true);
        let anchor = self.view_anchor();
        self.tiles.begin_frame();
        self.tile_edge = edge;
        self.scroll
            .scroll_to_item_strict(anchor / self.columns(), ScrollStrategy::Nearest);
        cx.emit(PaneEvent::Activate);
        cx.notify();
    }
    fn focus_input(&self, field: &Entity<InputState>, w: &mut Window, cx: &mut Context<Self>) {
        field.update(cx, |f, cx| {
            f.focus(w, cx);
            if self.session.mode == Mode::Save
                && field == &self.name
                && let Some(picker) = &self.session.picker
            {
                let value = f.value();
                let stem = picker.save_stem(&value);
                self.retained_suffix
                    .set((stem.end < value.len()).then(|| value[stem.end..].to_owned()));
                f.set_selected_range(stem, cx);
            } else {
                f.select_all(w, cx);
            }
        });
    }
    fn reload(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.load_listing(None, None, w, cx)
    }
    fn load_listing(
        &mut self,
        ready: Option<data::Listing>,
        first: Option<worker::ReadAhead>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.address.clear();
        self.omitted = 0;
        self.listing_owner = Arc::new(());
        self.deferred = false;
        if let Some(watch) = self.picker_watch.as_mut() {
            watch.set(if self.source.is_empty() {
                vec![self.session.path.clone()]
            } else {
                Vec::new()
            });
        }
        self.reset_listing_sizes(true);
        self.cancel_marquee(false);
        let ticket = self.generation.wrapping_add(1);
        self.generation = ticket;
        self.refresh_ticket = None;
        self.dirty = false;
        self.busy = true;
        self.error.clear();
        if self.typed && self.session.mode != Mode::Browse {
            self.reset_row_focus();
        } else {
            self.clear_selection(w, cx);
        }
        self.shown.clear();
        self.search.cancel_request();
        if self.source == "recent" {
            self.read_recent(ticket, w, cx);
            return;
        }
        self.recent.leave();
        if self.source == "search" {
            self.load_index_page(w, cx, ticket);
            return;
        }
        if self.is_shelf_panel() {
            self.shelf_load(ticket, w, cx);
            return;
        }
        if self.source == "bin" {
            self.rows.clear();
            self.busy = false;
            self.bin_list(cx);
            return;
        }
        if let Some(rows) = ready {
            self.finish_listing(Ok(rows), w, cx);
            return;
        }
        if let Some(first) = first {
            self.listing_owner = first.owner;
            if let Ok(result) = first.rows.try_recv() {
                self.finish_listing(result, w, cx);
            } else {
                cx.spawn_in(w, async move |this, cx| {
                    let Ok(result) = first.rows.recv().await else {
                        return;
                    };
                    let _ = this.update_in(cx, |s, w, cx| {
                        if s.generation == ticket {
                            s.finish_listing(result, w, cx);
                        }
                    });
                })
                .detach();
            }
            return;
        }
        let (path, source, storage, roots, picker, hidden) = (
            self.session.path.clone(),
            self.source.clone(),
            self.session.storage.clone(),
            self.session.roots.clone(),
            self.session.picker.clone(),
            self.session.show_hidden,
        );
        let protected = self.session.options.protected && hidden;
        let reveal = self.session.reveal.clone();
        let task = Arc::downgrade(&self.listing_owner);
        cx.notify();
        cx.spawn_in(w, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if source.is_empty() {
                        data::list_files(
                            &path,
                            picker.as_deref(),
                            hidden,
                            protected,
                            &reveal,
                            || task.strong_count() == 0,
                        )
                    } else {
                        data::sources_until(&source, &storage, &roots, picker.as_deref(), || {
                            task.strong_count() == 0
                        })
                        .map(Into::into)
                    }
                })
                .await;
            let _ = this.update_in(cx, |s, w, cx| {
                if ticket != s.generation {
                    return;
                }
                s.finish_listing(result, w, cx);
            });
        })
        .detach();
    }

    fn finish_listing(
        &mut self,
        result: Result<data::Listing, String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        if std::mem::take(&mut self.recent.record_new_tab)
            && result.is_ok()
            && self.source.is_empty()
        {
            self.record_visit(&self.session.path, true, cx);
        }
        let listing = match result {
            Ok(list) => list,
            Err(message) => {
                self.error = message;
                data::Listing::default()
            }
        };
        self.omitted = listing.omitted;
        self.rows = listing.rows;
        self.remember_source_count();
        self.refilter(w, cx);
        let mut reveal = std::mem::take(&mut self.session.reveal);
        let mut position = self.restore_position.take();
        selection::remap(&listing.aliases, &mut reveal, position.as_mut());
        self.restore_selection(reveal, position);
        if !self.typed && !self.selected.is_empty() {
            self.sync_picker_name(w, cx);
        }
        cx.notify();
    }

    fn restore_selection(&mut self, reveal: Vec<String>, position: Option<selection::Position>) {
        self.published_selection.changed();
        if !reveal.is_empty() {
            for (pos, index) in selection::matches(&reveal, &self.shown, &self.rows) {
                self.selected.insert(index);
                self.cursor.get_or_insert(pos);
            }
            self.anchor = self.cursor;
        }
        if let Some(position) = position {
            position.apply(self);
            // A viewport often ends on a partial row, especially at non-integer
            // scaling. Keep the real scroll offset and let layout clamp it.
            let mut scroll = self.scroll.0.borrow_mut();
            scroll.deferred_scroll_to_item = None;
            scroll.base_handle.set_offset(position.offset);
        } else if let Some(pos) = self.cursor {
            self.scroll
                .scroll_to_item(pos / self.columns(), ScrollStrategy::Nearest);
        }
    }
    fn reset_row_focus(&mut self) {
        self.neighbours = None;
        self.published_selection.changed();
        self.selected.clear();
        self.picker_hidden.clear();
        self.focus_only = None;
        self.jump.clear();
        self.cursor = None;
        self.anchor = None;
        self.overwrite = None;
    }
    fn leave_name_parent(&mut self) {
        self.name_parent = None;
        // Keep a Save As name across deliberate navigation, but no longer
        // use the previous location for its destination.
        if self.session.mode != Mode::Save {
            self.typed = false;
        }
    }
    fn clear_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.reset_row_focus();
        if matches!(self.session.mode, Mode::File | Mode::Folder) {
            self.leave_name_parent();
            self.name.update(cx, |f, cx| f.set_value("", w, cx));
        }
    }
    fn filter_title(source: &str) -> &'static str {
        match source {
            "" => t("筛选当前目录", "Filter this folder"),
            "recent" => t("搜索名称或路径", "Search names or paths"),
            "search" => t("搜索文件名", "Search file names"),
            _ => t("筛选", "Filter"),
        }
    }
    pub(super) fn virtual_location(&self) -> Option<(&'static str, &'static str)> {
        match self.source.as_str() {
            "recent" => Some((t("最近", "Recent"), "\u{e81c}")),
            "bin" => Some((t("回收站", "Recycle Bin"), "\u{e74d}")),
            _ => None,
        }
    }
    fn refilter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // The list may have been replaced by a refresh. Only paths survive
        // that boundary, never indices into the previous listing.
        let hidden = std::mem::take(&mut self.picker_hidden);
        if !self.typed || !self.selected.is_empty() {
            self.clear_selection(w, cx);
        }
        self.picker_hidden = hidden;
        if self.busy {
            return;
        }
        self.apply_filter(cx);
        if !self.picker_hidden.is_empty() {
            self.restore_picker_files(w, cx);
        }
    }
    fn apply_filter(&mut self, cx: &mut Context<Self>) {
        let value = self.filter.read(cx).value();
        if self.source == "recent" {
            self.recent
                .arrange(&self.rows, &mut self.shown, value.as_ref());
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            cx.notify();
            return;
        }
        // Search and virtual sources can append rows within one generation.
        let generation = self.source.is_empty().then_some(self.generation);
        let narrowed = self.name_filter.apply(
            generation,
            &self.rows,
            &mut self.shown,
            if self.source == "search" { "" } else { &value },
        );
        if !narrowed {
            self.order();
        } else if self.measure_folders() {
            self.sizes
                .prepare(&self.shown, &self.rows, self.sort == Sort::Size);
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }
    fn order(&mut self) {
        if self.measure_folders() {
            let by_size = self.sort == Sort::Size;
            self.sizes.prepare(&self.shown, &self.rows, by_size);
            if by_size {
                self.sizes.order(&mut self.shown, &self.rows, self.reverse);
                return;
            }
        }
        if self.source == "search" {
            return;
        }
        let rows = &self.rows;
        let sort = self.sort;
        let asc = !self.reverse;
        if sort == Sort::Name {
            if self.is_shelf_panel() && self.shelf_name_order {
                shelf_panel::order_names(rows, &mut self.shown, self.reverse);
                return;
            }
            if !asc {
                if self.source.is_empty() {
                    name_filter::descending(&self.rows, &mut self.shown);
                } else {
                    self.shown.reverse();
                }
            }
            return;
        }
        if sort == Sort::Type {
            view::order_by_type(&mut self.shown, rows, self.reverse);
            return;
        }
        self.shown.sort_by(|&a, &b| {
            let (a, b) = (&rows[a], &rows[b]);
            let cmp = if sort == Sort::Size {
                a.bytes.cmp(&b.bytes)
            } else {
                a.modified.cmp(&b.modified)
            };
            b.dir
                .cmp(&a.dir)
                .then(if asc { cmp } else { cmp.reverse() })
        });
    }
    fn visit(&self, cx: &App) -> Visit {
        Visit {
            path: self.session.path.clone(),
            source: self.source.clone(),
            search: self.search.snapshot(cx),
            filter: self.filter.read(cx).value().to_string(),
            selection: self.operation_paths(),
            position: selection::Position::capture(self),
        }
    }
    fn ready_for_refresh(&self) -> bool {
        self.visible
            && !self.address.checking()
            && !self.shelf_panel.reviewing()
            && !self.reading
            && !self.busy
            && self.refresh_ticket.is_none()
            && self.overwrite.is_none()
            && !self.creating
            && !self.ops.modal()
            && !self.ops.active()
            && !self.archives.modal()
            && !self.archives.active()
            && !self.bulk.modal()
            && !self.bulk.active()
            && !self.journal.holds_listing(self.source.is_empty())
            && !self.bin.modal()
            && !self.bin.active()
            && self.marquee.is_none()
            && !self.saving
    }

    // Keep the displayed list alive while re-enumerating. Capture the selection
    // at completion so input made during a slow directory read takes precedence.
    fn refresh_preserving(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.ready_for_refresh() {
            self.dirty = true;
            return;
        }
        if self.is_shelf_panel() {
            self.dirty = false;
            self.refresh_ticket = Some(self.generation);
            self.shelf_load(self.generation, w, cx);
            return;
        }
        if !self.source.is_empty() {
            let previous = self.visit(cx);
            self.restore_position = Some(previous.position);
            self.session.reveal = previous.selection;
            self.reload_picker_page(w, cx);
            return;
        }
        self.dirty = false;
        let ticket = self.generation;
        self.refresh_ticket = Some(ticket);
        let path = self.session.path.clone();
        let hidden = self.session.show_hidden;
        let protected = self.session.options.protected && hidden;
        let task = Arc::downgrade(&self.listing_owner);
        self.next_selection.begin();
        let visible_selection = self.operation_paths();
        let picker = self.session.picker.clone();
        let work = cx.background_executor().spawn(async move {
            data::list_files(
                &path,
                picker.as_deref(),
                hidden,
                protected,
                &visible_selection,
                || task.strong_count() == 0,
            )
        });
        cx.spawn_in(w, async move |this, cx| {
            let fresh = work.await;
            let _ = this.update_in(cx, |pane, w, cx| {
                if pane.refresh_ticket != Some(ticket) || pane.generation != ticket {
                    return;
                }
                pane.refresh_ticket = None;
                if !pane.ready_for_refresh() {
                    pane.dirty = true;
                    return;
                }
                match fresh {
                    Ok(data::Listing {
                        rows,
                        omitted,
                        aliases,
                    }) => {
                        pane.error.clear();
                        pane.omitted = omitted;
                        let reveal = pane.next_selection.finish();
                        let changed = pane.rows != rows || !reveal.is_empty();
                        pane.reset_listing_sizes(changed);
                        if changed {
                            let before = reveal.is_empty().then(|| {
                                (
                                    pane.operation_paths(),
                                    selection::Position::capture(pane),
                                    selection::Neighbours::capture(pane),
                                )
                            });
                            pane.generation = pane.generation.wrapping_add(1);
                            pane.rows = rows;
                            pane.refilter(w, cx);
                            if let Some((mut selected, mut position, neighbours)) = before {
                                selection::remap(&aliases, &mut selected, Some(&mut position));
                                pane.restore_selection(selected, Some(position));
                                if pane.selected.is_empty()
                                    && pane.focus_only.is_none()
                                    && !pane.shown.is_empty()
                                {
                                    pane.neighbours = neighbours;
                                }
                            } else {
                                pane.restore_selection(reveal, None);
                            }
                            if !pane.typed && !pane.selected.is_empty() {
                                pane.sync_picker_name(w, cx);
                            }
                        }
                    }
                    Err(e) => {
                        // Never replay a failed reveal during an unrelated later change.
                        let _ = pane.next_selection.finish();
                        pane.error = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn remember(&mut self, cx: &App) {
        if self.back.len() >= 64 {
            self.back.remove(0);
        }
        self.back.push(self.visit(cx));
        self.forward.clear();
    }

    fn go(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        self.go_and_select(path, None, w, cx);
    }
    fn go_and_select(
        &mut self,
        path: String,
        reveal: Option<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_shelf_panel() {
            cx.emit(PaneEvent::ShelfFolder(path, reveal));
            return;
        }
        if path.is_empty() {
            return;
        }
        self.load_known(path, reveal.into_iter().collect(), 0, w, cx);
    }
    fn navigate(&mut self, v: Visit, restore: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.change_location(v, restore, None, w, cx);
    }
    fn change_location(
        &mut self,
        v: Visit,
        restore: bool,
        ready: Option<data::Listing>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.history_menu = None;
        self.leave_name_parent();
        self.recent.record_new_tab = false;
        if ready.is_some()
            && v.source.is_empty()
            && (!self.source.is_empty() || self.session.path != v.path)
        {
            self.record_visit(&v.path, true, cx);
        }
        self.chooser.from_filter = false;
        self.session.path = v.path.clone();
        self.enter_picker_source(&v.source);
        self.source = v.source;
        self.search.restore(v.search, w, cx);
        self.session.reveal = v.selection;
        self.restore_position = restore.then_some(v.position);
        self.user_selection(cx);
        self.location.update(cx, |f, cx| f.set_value(v.path, w, cx));
        self.filter.update(cx, |f, cx| {
            f.set_placeholder(Self::filter_title(&self.source), w, cx);
            f.set_value(v.filter, w, cx)
        });
        self.focus.focus(w, cx);
        self.load_listing(ready, None, w, cx);
    }
}

impl Browser {
    fn at(&self) -> Option<&Row> {
        self.cursor
            .and_then(|pos| self.shown.get(pos))
            .and_then(|i| self.rows.get(*i))
    }
    fn multiple_files(&self) -> bool {
        self.session.mode == Mode::File && self.session.config["multiple"] == true
    }
    fn select(
        &mut self,
        pos: usize,
        toggle: bool,
        range: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.address.clear();
        self.user_selection(cx);
        self.focus_only = None;
        self.jump.clear();
        let Some(&i) = self.shown.get(pos) else {
            return;
        };
        self.search.change = Default::default();
        let multiple = self.session.config["multiple"] == true || self.session.mode == Mode::Browse;
        self.published_selection.changed();
        if !multiple || !toggle {
            self.selected.clear();
            self.picker_hidden.clear();
        }
        if range && multiple {
            let a = self.anchor.filter(|a| *a < self.shown.len()).unwrap_or(pos);
            self.anchor = Some(a);
            for n in a.min(pos)..=a.max(pos) {
                self.selected.insert(self.shown[n]);
            }
        } else {
            self.anchor = Some(pos);
            if toggle && multiple && self.selected.contains(&i) {
                self.selected.remove(&i);
            } else {
                self.selected.insert(i);
            }
        }
        if self.multiple_files() && (self.picker_selected_count() > 1 || range) {
            self.selected.retain(|id| !self.rows[*id].dir);
        }
        self.cursor = if self.selected.contains(&i) {
            Some(pos)
        } else {
            self.shown.iter().position(|n| self.selected.contains(n))
        };
        self.scroll
            .scroll_to_item(pos / self.columns(), ScrollStrategy::Nearest);
        self.error.clear();
        self.overwrite = None;
        self.focus.focus(w, cx);
        self.typed = false;
        self.sync_picker_name(w, cx);
        cx.notify();
    }
    fn sync_picker_name(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // The file manager doesn't render the modal picker's input. Building
        // a quoted list of names on each selection there only allocates.
        if self.session.mode == Mode::Browse
            || (self.session.mode == Mode::Save && self.selected.is_empty())
        {
            return;
        }
        let count = self.picker_selected_count();
        self.name_parent = if !self.source.is_empty()
            && count == 1
            && matches!(self.session.mode, Mode::File | Mode::Save)
        {
            self.picker_first_path()
                .and_then(|path| selection::result_parent(path, self.at().is_some_and(|r| r.dir)))
        } else {
            None
        };
        let text = if count > 128 {
            format!("{} {}", count, t("项", "items"))
        } else if count > 1 {
            self.picker_items()
                .map(|(path, _)| {
                    // Quoted names must still identify the same files when
                    // edited. A virtual list can span different parents.
                    let value = if self.source.is_empty() {
                        data::label(path)
                    } else {
                        path
                    };
                    format!("\"{value}\"")
                })
                .collect::<Vec<_>>()
                .join(" ")
        } else if let Some(path) = self.picker_hidden_paths().next() {
            data::label(path).to_owned()
        } else if let Some(row) = self.at().filter(|_| !self.selected.is_empty()) {
            if row.dir && self.session.mode != Mode::Folder {
                if self.session.mode == Mode::Save {
                    return;
                }
                String::new()
            } else {
                row.name.clone()
            }
        } else {
            String::new()
        };
        self.retained_suffix.set(None);
        self.name.update(cx, |f, cx| f.set_value(text, w, cx));
    }
    fn ask_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.source.is_empty() || self.saving || self.creating {
            return;
        }
        self.error.clear();
        self.creating = true;
        self.folder_input.update(cx, |f, cx| {
            f.set_value(t("新建文件夹", "New folder"), w, cx)
        });
        self.focus_input(&self.folder_input, w, cx);
        cx.notify();
    }
    fn cancel_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.creating = false;
        self.error.clear();
        self.focus.focus(w, cx);
        cx.notify();
    }
    fn make_folder(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.creating || self.saving {
            return;
        }
        let name = self.folder_input.read(cx).value().to_string();
        let parent = self.session.path.clone();
        self.saving = true;
        let task = cx
            .background_executor()
            .spawn(async move { files::new_folder(&parent, &name) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.saving = false;
                match result {
                    Ok(path) => {
                        s.cancel_folder(w, cx);
                        s.go(path, w, cx);
                    }
                    Err(e) => {
                        s.error = e;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
    fn active_dir(&self) -> Option<String> {
        if self.typed || self.picker_selected_count() != 1 {
            return None;
        }
        let r = self.at()?;
        r.dir.then(|| r.path.clone())
    }
    fn typed_paths(&self, cx: &App) -> Result<Vec<String>, String> {
        let name = self.name.read(cx).value();
        if let Some(path) = self
            .chosen_path(&name)
            .or_else(|| self.batch.literal(&name))
        {
            // An exact selection is a literal path, not a string to expand.
            return Ok(vec![path.to_owned()]);
        }
        address::resolve::typed_paths(
            self.name_parent
                .as_deref()
                .unwrap_or_else(|| Path::new(&self.session.path)),
            &name,
            self.session.mode == Mode::File && self.session.config["multiple"] == true,
            &self.session.roots,
        )
    }
    fn candidate(&self, cx: &App) -> Result<Value, String> {
        if self.typed || (self.session.mode == Mode::Save && self.selected.is_empty()) {
            if self.batch.len() > 0 && self.name.read(cx).value().trim().is_empty() {
                return Ok(json!({"paths":[]}));
            }
            return Ok(json!({"paths":self.typed_paths(cx)?}));
        }
        if self.selected.is_empty() && self.session.mode == Mode::Folder && self.source.is_empty() {
            return Ok(json!({"paths":[self.session.path]}));
        }
        picker_selection::candidate(self.picker_items(), self.source == "shelf")
    }
    fn accept(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.address.checking() {
            return;
        }
        if self.is_shelf_panel() {
            self.open_shelf_reference(w, cx);
            return;
        }
        if let Some(path) = self.active_dir()
            && self.session.mode != Mode::Folder
        {
            return self.go(path, w, cx);
        }
        let Some(p) = self.session.picker.clone() else {
            if let Some(row) = self.at() {
                let path = row.path.clone();
                if row.dir {
                    return self.go(path, w, cx);
                }
                if self.can_extract() {
                    self.browse_archive(w, cx);
                    return;
                }
                self.open_file(path, w, cx);
            }
            return;
        };
        let expected = match self.candidate(cx) {
            Ok(v) => v,
            Err(message) => {
                self.error = message;
                cx.notify();
                return;
            }
        };
        let mut args = expected.clone();
        if self.overwrite.take().is_some() {
            // Re-resolve the current name and suffix. Picker::save only accepts
            // confirmation for the same path and unchanged file identity.
            args["overwrite"] = true.into();
        }
        if self.batch.len() == 0 && args["paths"][0].as_str().is_none_or(str::is_empty) {
            self.error = t("请选择一个项目。", "Select exactly one item.").to_owned();
            cx.notify();
            return;
        }
        self.saving = true;
        self.error.clear();
        cx.notify();
        let revision = self.generation;
        let chosen = self
            .chosen_for_submission(&args)
            .map(|offer| (offer, self.session.roots.clone(), self.session.show_hidden));

        let basket = self.batch.snapshot();
        let directory_input = self.session.mode == Mode::Folder && self.typed;
        let roots = directory_input.then(|| self.session.roots.clone());
        let submitted = cx.background_executor().spawn(async move {
            if let Some((offer, roots, hidden)) = chosen
                && !offer.verify(&p, &roots, hidden)
            {
                return Ok(json!({"staleChoice":true}));
            }
            if !basket.is_empty() {
                return picker_basket::submit(&basket, &p, &args);
            }
            if let Some(roots) = roots
                && let Some(path) = args["paths"][0].as_str()
                && Path::new(path).is_file()
                && let Some(parent) = Path::new(path).parent().and_then(Path::to_str)
                && data::in_scope(parent, &roots)
            {
                // Navigate, never confirm the parent on behalf of the caller.
                return Ok(json!({"navigate":parent}));
            }
            // Match the previewed target. An existing folder named "report"
            // must not steal a save request for "report.txt".
            if let Some(path) = args["paths"][0].as_str()
                && args["paths"].as_array().is_some_and(|v| v.len() == 1)
                && p.matches(path)
                && p.save_suffix(Path::new(path)).is_none()
                && args["overwrite"] != true
                && Path::new(path).is_absolute()
                && Path::new(path).is_dir()
            {
                return Ok(json!({"navigate":path}));
            }
            p.submit(&args)
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = submitted.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.saving = false;
                if s.generation != revision || s.candidate(cx).as_ref() != Ok(&expected) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(v) if v["staleChoice"] == true => {
                        s.dismiss_choice(w, cx);
                        s.error = t(
                            "主窗口选区或文件已变化，请重新选择。",
                            "The selection or file changed. Select it again.",
                        )
                        .to_owned();
                    }
                    Ok(v) if v["confirmOverwrite"].is_string() => {
                        s.overwrite = Some(v);
                        s.focus.focus(w, cx);
                    }
                    Ok(v) if v["navigate"].is_string() => {
                        s.go(v["navigate"].as_str().unwrap().into(), w, cx)
                    }
                    Ok(v) => s.session.picker().choose(&v["paths"]),
                    Err(e) => {
                        s.batch.review_failed_submission();
                        s.error = e;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    // Shell associations can wait for another application. Do not run the
    // handler on GPUI's foreground thread. Coalesce repeated requests for
    // the same path only while the original launch is outstanding.
    fn open_file(&mut self, path: String, w: &Window, cx: &mut Context<Self>) {
        if !self.opening.insert(path.clone()) {
            return;
        }
        let owner = placement::hwnd(w).unwrap_or(0);
        let ticket = self.generation;
        let source = path.clone();
        enum Opened {
            Folder(String),
            Recycled,
            Launched,
        }
        let work = cx.background_spawn(async move {
            if files::shortcut::is_link(Path::new(&source))
                && let Some(folder) = crate::previews::linked_directory(Path::new(&source))
            {
                return Ok(Opened::Folder(folder));
            }
            files::shortcut::open(&source, owner).map(|removed| {
                if removed {
                    Opened::Recycled
                } else {
                    Opened::Launched
                }
            })
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.opening.remove(&path);
                match result {
                    Ok(Opened::Folder(folder)) => {
                        // A slow shortcut must not take over a newer navigation.
                        if s.visible
                            && s.generation == ticket
                            && s.at().is_some_and(|r| r.path == path)
                            && !s.reading
                            && !s.ops.modal()
                            && !s.creating
                        {
                            s.go(folder, w, cx);
                        }
                    }
                    Ok(Opened::Recycled) => cx.emit(PaneEvent::Refresh),
                    Ok(Opened::Launched) => {
                        s.record_visit(&path, false, cx);
                        if s.source == "recent" {
                            s.refresh_preserving(w, cx);
                        }
                    }
                    Err(error) => s.notify_operation(error, true, cx),
                }
            });
        })
        .detach();
    }
    fn open_item(&mut self, pos: usize, w: &mut Window, cx: &mut Context<Self>) {
        self.select(pos, false, false, w, cx);
        if !self.is_shelf_panel()
            && let Some(dir) = self.active_dir()
        {
            self.go(dir, w, cx);
        } else {
            self.accept(w, cx);
        }
    }
    fn browse_source(&mut self, kind: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.mode == Mode::Browse && kind == "shelf" {
            cx.emit(PaneEvent::Shelf);
            return;
        }
        if self.is_shelf_panel() {
            cx.emit(PaneEvent::ShelfSource(kind.to_owned()));
            return;
        }
        if self.source == kind && kind == "search" {
            self.focus_input(&self.filter, w, cx);
            return;
        }
        if self.source != kind {
            self.remember(cx);
            self.recent.record_new_tab = false;
            self.leave_name_parent();
            self.search.restore(Default::default(), w, cx);
        }
        let term = if kind == "search"
            && self.session.mode != Mode::Browse
            && self.source.is_empty()
            && self.shown.is_empty()
            && !self.busy
            && self.error.is_empty()
            && self.picker_hidden_count() == 0
        {
            self.filter.read(cx).value().trim().to_owned()
        } else {
            String::new()
        };
        self.chooser.from_filter = !term.is_empty();
        self.enter_picker_source(kind);
        self.source = kind.into();
        self.user_selection(cx);
        self.session.reveal.clear();
        self.filter.update(cx, |f, cx| {
            f.set_placeholder(Self::filter_title(kind), w, cx);
            f.set_value(term, w, cx)
        });
        if kind == "search" {
            self.focus_input(&self.filter, w, cx);
        } else {
            self.focus.focus(w, cx);
        }
        self.reload(w, cx);
    }
    // GPUI translates Windows XBUTTON1/2 into Navigate. Dispatch on press only,
    // directly to the pane history, independent of keyboard remapping.
    fn mouse_history(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let MouseButton::Navigate(direction) = e.button else {
            return;
        };
        w.prevent_default();
        cx.stop_propagation();
        if self.history_menu.is_some()
            || self.saving
            || self.creating
            || self.overwrite.is_some()
            || self.is_shelf_panel()
            || self.marquee.is_some()
            || cx.has_active_drag()
        {
            return;
        }
        self.history(direction == NavigationDirection::Back, w, cx);
    }

    fn history(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.is_shelf_panel() {
            cx.emit(PaneEvent::Shelf);
            return;
        }
        let previous = self.address.distance();
        if previous == 0 && back && self.back.is_empty() && !self.source.is_empty() {
            self.go(self.session.path.clone(), w, cx);
        } else {
            self.visit_history(previous + if back { -1 } else { 1 }, w, cx);
        }
    }
    fn up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.source.is_empty() {
            return self.history(true, w, cx);
        }
        if let Some(parent) = Path::new(&self.session.path).parent() {
            let previous = self.session.path.clone();
            self.go_and_select(parent.to_string_lossy().into_owned(), Some(previous), w, cx);
        }
    }
    fn preview(&mut self, cx: &mut Context<Self>) {
        if self.session.mode == Mode::Browse {
            if self.at().is_some() {
                cx.emit(PaneEvent::Preview);
            }
            return;
        }
        if let Some(a) = self.picker_preview() {
            if self.detached {
                return;
            }
            self.detached = true;
            let roots = self.session.roots.clone();
            let task = cx
                .background_executor()
                .spawn(async move { crate::desktop_look::native(&a, &roots) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |s, cx| {
                    s.detached = false;
                    if let Err(e) = result {
                        s.error = e;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
    fn keyboard(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.mode != Mode::Browse && e.keystroke.key == "escape" {
            if self.picker_composing(cx) {
                // Leave composition cancellation to the focused input/IME.
                return;
            }
            if e.is_held {
                cx.stop_propagation();
                return;
            }
        }
        if self.history_menu.is_some() {
            self.history_key(e, w, cx);
            return;
        }
        // Browsers are already routed by Workspace. A modal picker owns its
        // own input scope and shares just the folder navigation commands.
        let routed;
        let e = if self.session.mode != Mode::Browse && !self.creating && self.overwrite.is_none() {
            let list = self.focus.is_focused(w);
            let Some(event) = keys::route(e, cx, |scope, key| match scope {
                keys::Scope::Picker => {
                    !matches!(key, "F11" | "F12") || self.session.recipient.is_some()
                }
                keys::Scope::Main => {
                    keys::in_picker(key)
                        && (list || !matches!(key, "Backspace" | "Space" | "Ctrl+A"))
                }
                _ => false,
            }) else {
                return;
            };
            routed = event;
            routed.as_ref()
        } else {
            e
        };
        if self.marquee.is_some() {
            if e.keystroke.key == "escape" {
                self.cancel_marquee(true);
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if self.session.mode == Mode::Browse {
            if self.is_shelf_panel()
                && e.keystroke.key == "escape"
                && self.shelf_dismiss_confirmation()
            {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.journal.modal() {
                self.journal_key(e, w, cx);
                return;
            }
            if self.source == "bin" {
                if self.bin_key(e, w, cx) {
                    return;
                }
            } else if !self.creating {
                if self.bulk.modal() {
                    self.bulk_key(e, w, cx);
                    return;
                }
                if self.archives.modal() {
                    self.archive_key(e, w, cx);
                    return;
                }
                if !self.ops.modal() && (self.journal_key(e, w, cx) || self.archive_key(e, w, cx)) {
                    return;
                }
            }
        }
        if self.session.mode == Mode::Browse
            && self.source != "bin"
            && !self.creating
            && self.ops_key(e, w, cx)
        {
            return;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let edit = !self.focus.is_focused(w);
        if self.source == "recent" && self.recent.confirming && key == "escape" {
            self.recent.confirming = false;
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.session.mode != Mode::Browse
            && !self.creating
            && self.overwrite.is_none()
            && (self.basket_key(e, w, cx) || self.picker_shortcut(e, w, cx))
        {
            cx.stop_propagation();
            return;
        }
        if e.is_held && key == "enter" {
            cx.stop_propagation();
            return;
        }
        if self.creating {
            if key == "escape" && !self.saving {
                self.cancel_folder(w, cx);
                cx.stop_propagation();
            }
            return;
        }
        if m.alt
            && !m.control
            && !m.shift
            && key == "down"
            && !self.saving
            && self.overwrite.is_none()
        {
            self.show_history(w, cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape"
            && self.overwrite.is_none()
            && self.location.read(cx).focus_handle(cx).is_focused(w)
        {
            self.abandon_address(w, cx);
            cx.stop_propagation();
            return;
        }
        if key == "escape" && self.address.travelling() {
            self.address.clear();
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.source == "search" && self.search_key(e, w, cx) {
            cx.stop_propagation();
            return;
        }
        if self.overwrite.is_some() {
            match key {
                "escape" => {
                    self.overwrite = None;
                    cx.notify();
                }
                "enter" => self.accept(w, cx),
                _ => (),
            }
        } else if (m.control && key == "l") || (m.alt && key == "d") || key == "f4" {
            self.focus_input(&self.location, w, cx);
        } else if key == "f6" {
            if self.location.read(cx).focus_handle(cx).is_focused(w) {
                self.focus_input(&self.filter, w, cx);
            } else if self.filter.read(cx).focus_handle(cx).is_focused(w)
                && self.session.mode != Mode::Browse
            {
                self.focus_input(&self.name, w, cx);
            } else if edit {
                self.focus.focus(w, cx);
            } else {
                self.focus_input(&self.location, w, cx);
            }
        } else if m.alt && key == "n" && self.session.mode != Mode::Browse {
            self.focus_input(&self.name, w, cx);
        } else if m.control && m.shift && key == "n" {
            self.ask_folder(w, cx);
        } else if m.control && !m.alt && !m.shift && key == "k" {
            self.focus_input(&self.filter, w, cx);
        } else if m.control
            && m.shift
            && !m.alt
            && key == "enter"
            && !edit
            && self.session.mode == Mode::Browse
        {
            if !e.is_held && self.selected.len() == 1 {
                self.locate_new_tab(cx);
            }
        } else if m.control && key == "f" {
            self.browse_source("search", w, cx);
        } else if (m.control && key == "r") || key == "f5" {
            self.manual_refresh(w, cx);
        } else if m.alt && key == "left" {
            self.history(true, w, cx);
        } else if m.alt && key == "right" {
            self.history(false, w, cx);
        } else if m.alt && key == "up" {
            self.up(w, cx);
        } else if key == "escape" {
            if self.session.mode != Mode::Browse {
                if self.filter.read(cx).value().is_empty() {
                    self.session.picker().close_request();
                } else {
                    self.filter.update(cx, |f, cx| f.set_value("", w, cx));
                    self.user_selection(cx);
                    if self.source == "search" {
                        self.query_edited(w, cx);
                    } else {
                        self.filter_picker_files(w, cx);
                    }
                    self.focus.focus(w, cx);
                }
            } else if self.source.is_empty()
                && (!edit || self.filter.read(cx).focus_handle(cx).is_focused(w))
                && !self.filter.read(cx).value().is_empty()
            {
                self.clear_folder_filter(w, cx);
            } else if edit {
                self.focus.focus(w, cx);
            } else if !self.source.is_empty() {
                self.history(true, w, cx);
            } else {
                self.user_selection(cx);
                self.clear_selection(w, cx);
                cx.notify();
            }
        } else if edit && !(key == "down" && self.filter.read(cx).focus_handle(cx).is_focused(w)) {
            return;
        } else if m.control
            && key == "a"
            && (self.session.config["multiple"] == true || self.session.mode == Mode::Browse)
        {
            if self.multiple_files() {
                // Keep folders navigable without sending them to a caller
                // that requested only files.
                self.user_selection(cx);
                self.clear_selection(w, cx);
                for (pos, &id) in self.shown.iter().enumerate() {
                    if !self.rows[id].dir {
                        self.selected.insert(id);
                        self.anchor.get_or_insert(pos);
                        self.cursor = Some(pos);
                    }
                }
                self.error.clear();
                self.sync_picker_name(w, cx);
                cx.notify();
            } else if self.shown.len() >= 2 {
                self.select(0, false, false, w, cx);
                self.select(self.shown.len() - 1, false, true, w, cx);
            } else {
                self.select(0, false, false, w, cx);
            }
        } else if m.control && key == "c" {
            let paths = self
                .selected
                .iter()
                .map(|i| self.rows[*i].path.clone())
                .collect::<Vec<_>>();
            if !paths.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(paths.join("\r\n")));
            }
        } else {
            if self.list_key(e, w, cx) {
                cx.stop_propagation();
                return;
            }
            match key {
                "enter" => self.accept(w, cx),
                "backspace" => self.history(true, w, cx),
                "space" if !e.is_held => self.preview(cx),
                _ => return,
            }
        }
        cx.stop_propagation();
    }
}
