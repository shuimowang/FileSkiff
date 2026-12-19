#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod archive;
mod automation;
mod background;
mod batch_rename;
mod browser;
mod copy_log;
mod desktop_canvas;
mod desktop_data;
mod desktop_host;
mod desktop_look;
mod desktop_surface;
mod file_manager;
mod files;
mod i18n;
mod index;
mod infotip;
mod integration_cleanup;
mod lan;
mod launch;
mod lock_info;
mod monitor;
mod packages;
mod path_entry;
mod picker;
mod preferences;
mod preview_reply;
mod previews;
mod profile_cleanup;
mod quicker;
mod recent;
mod shelf;
mod shell_menu;
mod startup;
mod taskbar_shell;
mod thumbnails;
mod uninstall;
mod update;
mod user_registry;
mod window_context;

use base64::Engine;
use browser::Browser;
use files::Place;
use i18n::t;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::windows::WindowExtWindows,
    window::{Icon, WindowBuilder},
};
use wry::{DragDropEvent, NewWindowResponse, WebContext, WebViewBuilder};

const BROWSER_SCHEME: &str = "qingyu";

enum DesktopEvent {
    Automation(automation::Incoming),
    Reply(Value),
    UpdateProgress(u64, u64),
    BinProgress(files::bin::Progress),
    FilesChanged,
    ShelfChanged,
    ExternalDrop(Value),
    ShelfDrag(u64, files::drag::Prepared),
    Caption(String),
    Theme(tao::window::Theme),
    Present,
    LookEnd,
    DesktopPrepared,
    DesktopClaim(Option<Box<automation::Incoming>>),
    PickFolder(u64, String),
    Picked(Option<Value>),
    Prepared(String, mpsc::Sender<bool>),
    MonitorOpen,
    StartUninstall(u64),
    ShutdownComplete,
}

#[derive(Deserialize)]
struct Request {
    id: u64,
    command: String,
    #[serde(default)]
    args: Value,
}

const NORMAL_MESSAGE_BYTES: usize = 1 << 20;
const BULK_MESSAGE_BYTES: usize = 32 << 20;

fn parse_request(raw: &str) -> Result<Request, (u64, &'static str)> {
    // A 20,000-item selection can easily exceed 1 MiB as UTF-8 paths.
    // Inspect just the envelope for oversized messages so we can resolve the
    // originating promise even if its payload has to be rejected.
    if raw.len() > NORMAL_MESSAGE_BYTES {
        #[derive(Deserialize)]
        struct Header {
            id: u64,
            command: String,
        }
        let header: Header =
            serde_json::from_str(raw).map_err(|_| (0, t("请求格式无效。", "Invalid request.")))?;
        if raw.len() > BULK_MESSAGE_BYTES
            || !matches!(
                header.command.as_str(),
                "browse"
                    | "shelf"
                    | "shelf_drag"
                    | "copy_files"
                    | "copy_text"
                    | "recycle"
                    | "transfer"
                    | "archive_create"
                    | "batch_rename_preview"
                    | "batch_rename_apply"
                    | "cli_result"
                    | "picker_submit"
            )
        {
            return Err((
                header.id,
                t(
                    "所选项目数据过大，请分批操作。",
                    "Too much data. Select fewer items and try again.",
                ),
            ));
        }
    }
    let req: Request =
        serde_json::from_str(raw).map_err(|_| (0, t("请求格式无效。", "Invalid request.")))?;
    if req.args["retain"]
        .as_array()
        .is_some_and(|paths| paths.len() > 20_000)
    {
        return Err((
            req.id,
            t(
                "一次操作最多选择 20,000 个项目。",
                "Select up to 20,000 items at a time.",
            ),
        ));
    }
    Ok(req)
}

struct ActiveWatches {
    watcher: RecommendedWatcher,
    paths: HashSet<PathBuf>,
    profile: PathBuf,
    browsing_profile: Arc<std::sync::atomic::AtomicBool>,
}

impl ActiveWatches {
    fn update(&mut self, mut targets: HashSet<PathBuf>) {
        // Keep the shelf subscription across folder and tab changes.
        self.browsing_profile.store(
            targets.contains(&self.profile),
            std::sync::atomic::Ordering::Relaxed,
        );
        targets.insert(self.profile.clone());
        for removed in self.paths.difference(&targets) {
            let _ = self.watcher.unwatch(removed);
        }
        let mut watched: HashSet<PathBuf> = self.paths.intersection(&targets).cloned().collect();
        for added in targets.difference(&self.paths) {
            if self
                .watcher
                .watch(added, RecursiveMode::NonRecursive)
                .is_ok()
            {
                watched.insert(added.clone());
            }
        }
        self.paths = watched;
    }
}

struct Model {
    preferences: Arc<preferences::Preferences>,
    standby: Arc<background::Profile>,
    initial: Vec<launch::Target>,
    automation: Arc<automation::Host>,
    scopes: Vec<String>,
    browser: Arc<Browser>,
    active_watches: Mutex<Option<ActiveWatches>>,
    storage: PathBuf,
    bin: files::bin::Bin,
    archive_home: PathBuf,
    index: std::sync::OnceLock<index::IndexService>,
    picker: Option<Arc<picker::Picker>>,
    updater: update::Updater,
    lan: lan::Service,
    hwnd: isize,
    context: window_context::Context,
    context_order: Mutex<u64>,
}

impl Model {
    fn new(
        storage: PathBuf,
        preferences: preferences::Preferences,
        standby: Arc<background::Profile>,
        initial: Vec<launch::Target>,
        automation: Arc<automation::Host>,
        scopes: Vec<String>,
        hwnd: isize,
        proxy: EventLoopProxy<DesktopEvent>,
        picker: Option<Arc<picker::Picker>>,
    ) -> Self {
        let home = get_profile();
        let browser = Arc::new(Browser::default());
        let changed_browser = Arc::clone(&browser);
        let updater = update::Updater::new(proxy.clone());
        let profile = storage.clone();
        let browsing_profile = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let profile_open = browsing_profile.clone();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = &event {
                if matches!(event.kind, notify::EventKind::Access(_)) {
                    return;
                }
                // Reuse the directory watcher. Profile writes such as session saves
                // must not trigger reloads of the user's other folders.
                if !event.paths.is_empty()
                    && event.paths.iter().all(|p| p.parent() == Some(&profile))
                {
                    if event
                        .paths
                        .iter()
                        .any(|p| p.file_name() == Some(OsStr::new(shelf::FILE_NAME)))
                    {
                        let _ = proxy.send_event(DesktopEvent::ShelfChanged);
                    }
                    if !profile_open.load(std::sync::atomic::Ordering::Relaxed) {
                        return;
                    }
                }
            }
            changed_browser.invalidate();
            let _ = proxy.send_event(DesktopEvent::FilesChanged);
        })
        .ok()
        .map(|watcher| ActiveWatches {
            watcher,
            paths: HashSet::new(),
            profile: storage.clone(),
            browsing_profile,
        });
        let archive_home = if scopes.is_empty() {
            home.clone()
        } else {
            storage.clone()
        };
        Self {
            standby,
            storage: storage.clone(),
            preferences: Arc::new(preferences),
            initial,
            automation,
            bin: Default::default(),
            archive_home,
            updater,
            lan: lan::Service::default(),
            hwnd,
            context: window_context::Context::new(hwnd),
            context_order: Mutex::new(0),
            index: Default::default(),
            picker,
            scopes,
            browser,
            active_watches: Mutex::new(watcher),
        }
    }

    fn load_state(&self) -> Value {
        let (state, state_error) = self.preferences.load();
        let language = state["prefs"]["language"]
            .as_str()
            .and_then(i18n::supported_preference)
            .unwrap_or(i18n::FOLLOW_SYSTEM);
        i18n::select(language);
        let defaults = files::locations();
        let (boot, targets) = self.automation.boot();
        let initial = if targets.is_empty() {
            &self.initial
        } else {
            &targets
        };
        let path = initial
            .first()
            .map(|target| target.folder.clone())
            .or_else(|| {
                defaults
                    .iter()
                    .find(|p| p.kind == "documents")
                    .map(|p| p.path.clone())
            })
            .or_else(|| defaults.first().map(|p| p.path.clone()))
            .unwrap_or_else(|| "C:\\".into());
        let imported = import_favorites(&defaults, &self.scopes);
        json!({"path": path, "picker": self.picker.as_ref().map(|p| p.config()), "launch": initial,"automation":boot, "state": state, "stateError": state_error, "favorites": imported,
            "language": language, "locale": i18n::ui(),
            "locations": defaults, "previewFormats": previews::formats(), "about": self.updater.about()})
    }

    fn publish_context(&self, id: u64, snapshot: Option<&Value>) -> Result<(), String> {
        // Jobs can finish out of order. Revocation and window close must win
        // against an earlier selection update still queued on another worker.
        let mut last = self.context_order.lock().unwrap_or_else(|p| p.into_inner());
        if id <= *last {
            return Ok(());
        }
        *last = id;
        self.context.update(snapshot)
    }

    fn dispatch(
        &self,
        req: &Request,
        cancelled: &dyn Fn() -> bool,
        events: &EventLoopProxy<DesktopEvent>,
    ) -> Result<Value, String> {
        let a = &req.args;
        let path = || text(a, "path");
        let result = match req.command.as_str() {
            "load_state" => Ok(self.load_state()),
            "desktop_look_open" => {
                let path = path()?;
                if !Path::new(path).is_absolute() {
                    return Err(t("请求格式无效。", "Invalid request.").into());
                }
                if a["select"] == true || Path::new(path).is_dir() {
                    automation::open_from_desktop(path, a["select"] == true, &self.scopes).map(unit)
                } else {
                    files::open(path).map(unit)
                }
            }
            "packages_list" => packages::list().map(|items| json!(items)),
            "packages_remove" => packages::remove(&strings(a, "ids")?).map(|report| json!(report)),
            "integration" => launch::integration(a, self.hwnd),
            "command_help" => Ok(automation::help_catalog()),
            "background" => self.standby.request(a),
            "new_window" => background::new_window(text(a, "path")?, &self.scopes),
            "operations" => files::operations(a),
            "compare" => files::compare::request(a),
            "copy_failures" => files::copy_failures(a),
            "copy_retry" => files::copy_retry(a),
            "shelf" => shelf::request(a),
            "recent" => recent::request(&self.storage, a),
            "bin" => self.bin.request(a, self.hwnd, cancelled, |progress| {
                let _ = events.send_event(DesktopEvent::BinProgress(progress));
            }),
            "window_context" => self.publish_context(req.id, a.get("snapshot")).map(unit),
            "cli_result" => {
                let mut reply = a["reply"].clone();
                if let Some(snapshot) = a.get("snapshot") {
                    if self.publish_context(req.id, Some(snapshot)).is_err() {
                        reply["ok"] = false.into();
                        reply["error"] = "not_ready".into();
                        reply["message"] = "The window could not publish its state.".into();
                        reply["safeToRetry"] = false.into();
                    } else if reply["ok"] == true {
                        if let Some(fields) = snapshot.as_object() {
                            reply.as_object_mut().unwrap().extend(fields.clone());
                        }
                    }
                }
                self.automation.finish(reply);
                Ok(Value::Null)
            }
            "lan" => self.lan.request(a),
            "update_check" => self.updater.check(),
            "update_install" => self.updater.install(text(a, "version")?),
            "update_cancel" => Ok(unit(self.updater.cancel())),
            "project_page" => update::open_page(text(a, "page")?).map(unit),
            "save_state" => self.preferences.save(req.id, a),
            "picker_tabs" if self.picker.is_some() => {
                Ok(json!(automation::open_folders(&self.scopes)))
            }
            "picker_submit" if let Some(picker) = &self.picker => {
                let result = picker.submit(a)?;
                if result["paths"].is_array() {
                    let _ = events.send_event(DesktopEvent::Picked(Some(result)));
                    return Ok(Value::Null);
                }
                Ok(result)
            }
            "browse" => self.browser.browse_filtered(req, self.picker.as_deref()),
            "page" | "locate_item" => self.browser.snapshot_query(a, req.command == "locate_item"),
            "preview" | "shortcut_location" | "preview_transcode" | "preview_compat"
            | "preview_assets" | "picture_detail" | "picture_copy" | "picture_export"
            | "pdf_page" | "pdf_find" | "pdf_text" | "sheet_page" | "sheet_find" => {
                previews::worker::request(&req.command, a, self.hwnd, cancelled)
            }
            "preview_save_text" => previews::save_text(
                path()?,
                text(a, "token")?,
                a["value"]
                    .as_str()
                    .ok_or(t("缺少文本内容。", "Missing text."))?,
            )
            .map(unit),
            "preview_copy_text" => previews::copy_text(path()?).map(unit),
            "preview_release_media" => Ok(unit(previews::release_media(text(a, "uri")?))),
            "icons" => previews::icons(a),
            "drive_space" => files::drive_space(path()?).map(|d| json!(d)),
            "folder_tip" => Ok(infotip::summary(
                path()?,
                flag(a, "showHidden"),
                flag(a, "showProtected"),
            )),
            "search" => self
                .index
                .get_or_init(|| {
                    index::IndexService::new(
                        index_database(&self.scopes),
                        self.scopes.iter().map(PathBuf::from).collect(),
                        get_profile(),
                    )
                })
                .request(a),
            "monitor" if matches!(a["action"].as_str(), Some("choose" | "locate")) => {
                monitor::local(self.hwnd, a)
            }
            "monitor" => self.standby.monitor(a),
            "archive_list" | "archive_preview" | "archive_unlock" | "archive_create"
            | "archive_extract" | "archive_forget" | "archive_cancel" => {
                archive::handle(&req.command, a, &self.archive_home)
            }
            "open" => files::open(path()?).map(unit),
            "terminal" => {
                files::open_terminal(path()?, text(a, "kind").unwrap_or("default")).map(unit)
            }
            "properties" => files::show_properties(path()?).map(unit),
            "copy_text" => files::copy_text(text(a, "text")?).map(unit),
            "copy_files" => files::copy_file_paths(&strings(a, "paths")?, flag(a, "cut")).map(unit),
            "recycle" => {
                let retry = a.get("retry").map(|_| strings(a, "retry")).transpose()?;
                files::recycle(&strings(a, "paths")?, retry.as_deref())
            }
            "file_holders" => Ok(Value::Array(lock_info::inspect(
                Path::new(path()?),
                a["retry"].as_str().unwrap_or_default(),
            ))),
            "release_lock" => {
                lock_info::release(Path::new(path()?), text(a, "retry")?, text(a, "ticket")?)
            }
            "paste" => files::paste(path()?).map(|d| json!(d)),
            "rename" => files::rename(path()?, text(a, "name")?).map(|d| json!(d)),
            "batch_rename_preview" => batch_rename::preview(a),
            "batch_rename_apply" => batch_rename::apply(a),
            "dissolve" => files::dissolve(path()?).map(|d| json!(d)),
            "new_folder" => files::new_folder(path()?, text(a, "name")?).map(|d| json!(d)),
            "transfer" => {
                files::transfer(&strings(a, "paths")?, path()?, flag(a, "move")).map(|d| json!(d))
            }
            "watch" => {
                let roots = strings(a, "paths")?
                    .into_iter()
                    .take(2)
                    .map(PathBuf::from)
                    .collect();
                if let Some(watches) = &mut *self
                    .active_watches
                    .lock()
                    .map_err(|_| t("目录监视正忙。", "Folder monitoring is busy."))?
                {
                    watches.update(roots);
                }
                Ok(Value::Null)
            }
            _ => Err(t("未知文件管理命令。", "Unknown file operation.").into()),
        };
        // Shell notifications may arrive after the next browse or not at all
        // (network paths, unwatched destinations, and partial multi-file writes).
        if matches!(
            req.command.as_str(),
            "new_folder"
                | "rename"
                | "batch_rename_apply"
                | "dissolve"
                | "recycle"
                | "transfer"
                | "copy_retry"
                | "paste"
                | "archive_create"
                | "archive_extract"
                | "preview_save_text"
                | "picture_export"
        ) || (req.command == "bin" && a["action"] == "restore")
            || (req.command == "shelf" && matches!(a["action"].as_str(), Some("copy" | "move")))
            || (req.command == "compare" && a["action"] == "sync")
            || (req.command == "operations"
                && matches!(a["action"].as_str(), Some("undo" | "redo")))
        {
            self.browser.invalidate();
        }
        result
    }
}

fn text<'a>(a: &'a Value, key: &str) -> Result<&'a str, String> {
    a.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.contains('\0'))
        .ok_or_else(|| i18n::fmt!("缺少参数 {key}。", "Missing parameter: {key}."; key))
}

fn flag(a: &Value, key: &str) -> bool {
    a.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn number(a: &Value, key: &str, default: u64) -> u64 {
    a.get(key).and_then(Value::as_u64).unwrap_or(default)
}

fn strings(a: &Value, key: &str) -> Result<Vec<String>, String> {
    let values = a
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| i18n::fmt!("缺少参数 {key}。", "Missing parameter: {key}."; key))?;
    if values.len() > 20_000 {
        return Err(t(
            "操作超过 20,000 个项目。",
            "This operation exceeds 20,000 items.",
        )
        .into());
    }
    values
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|s| !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| t("项目路径无效。", "Invalid item path.").into())
        })
        .collect()
}

fn unit(_: ()) -> Value {
    Value::Null
}

fn get_profile() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("QingyuExplorer")
}

fn scope_key(scopes: &[String]) -> String {
    let mut all: Vec<String> = scopes.iter().map(|s| s.to_uppercase()).collect();
    all.sort();
    all.dedup();
    Sha256::digest(all.join("\n"))
        .iter()
        .take(12)
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn import_favorites(locations: &[Place], scopes: &[String]) -> Vec<Value> {
    let profile = get_profile();
    let root = if scopes.is_empty() {
        profile
    } else {
        profile.join("Index").join("Scopes").join(scope_key(scopes))
    };
    let make = |p: &Place| json!({"name":p.name,"path":p.path,"kind":p.kind});
    let Ok(data) = fs::read_to_string(root.join("Favorites").join("places.v2")) else {
        return locations
            .iter()
            .filter(|p| matches!(p.kind, "desktop" | "downloads" | "documents" | "pictures"))
            .map(make)
            .collect();
    };
    let mut result = Vec::new();
    for line in data.lines().skip(1).take(500) {
        if let Some(place) = line.strip_prefix("known\t") {
            if let Some(location) = locations
                .iter()
                .find(|p| p.kind == place || (place == "user-profile" && p.kind == "home"))
            {
                result.push(make(location));
            }
        } else if let Some(path) = line
            .strip_prefix("path\t")
            .or_else(|| line.strip_prefix("legacy\t"))
        {
            let decoded = path
                .strip_prefix("!utf16:")
                .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
                .and_then(|bytes| {
                    String::from_utf16(
                        &bytes
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect::<Vec<_>>(),
                    )
                    .ok()
                });
            let path = decoded.as_deref().unwrap_or(path);
            if Path::new(path).is_absolute() {
                let name = Path::new(path)
                    .file_name()
                    .and_then(OsStr::to_str)
                    .unwrap_or(path);
                result.push(json!({"name":name,"path":path,"kind":"folder"}));
            }
        }
    }
    result
}

fn response(id: u64, result: Result<Value, String>) -> Value {
    match result {
        Ok(value) => json!({"id":id,"data":value}),
        Err(error) => json!({"id":id,"error":error}),
    }
}

fn main() {
    i18n::select(i18n::FOLLOW_SYSTEM);
    let mut arguments = std::env::args().skip(1);
    let command = arguments.next();
    if command.as_deref() == Some("--desktop-surface") {
        if let Err(error) = desktop_surface::run(arguments.collect()) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--standby") {
        if background::standby(arguments.collect()).is_err() {
            std::process::exit(1);
        }
        return;
    }
    if matches!(command.as_deref(), Some("--quicker-fm" | "--fm-launch")) {
        if file_manager::run(command.as_deref().unwrap(), arguments.collect()).is_err() {
            eprintln!("FileSkiff could not process the file manager request.");
            std::process::exit(1);
        }
        return;
    }
    let mut picking = None;
    if !matches!(
        command.as_deref(),
        Some(
            "--preview-worker"
                | "--index-worker"
                | "--quicker-sha256"
                | "--cli-host"
                | "--desktop-prime"
                | "--desktop-look"
                | "--monitor-panel"
        )
    ) {
        let cli_args = std::env::args().skip(1).collect::<Vec<_>>();
        picking = picker::parse(&cli_args)
            .unwrap_or_else(|message| picker::fail("invalid_argument", &message));
        if picking.is_none() && automation::handles(&cli_args) {
            std::process::exit(automation::run(cli_args));
        }
    }
    if command.as_deref() == Some("--version") {
        launch::print_message(concat!("FileSkiff ", env!("CARGO_PKG_VERSION")), true);
        return;
    }
    if command.as_deref() == Some("--preview-worker") {
        if previews::worker::serve().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if command.as_deref() == Some("--index-worker") {
        if let Err(error) = index::serve(arguments) {
            println!("{}", json!({"error":error}));
            std::process::exit(1);
        }
        return;
    }
    let result = if command.as_deref() == Some("--uninstall") && arguments.next().is_none() {
        uninstall::run()
    } else {
        desktop(picking.clone())
    };
    if let Err(error) = result {
        if picking.is_some() {
            picker::fail("launch_failed", &error);
        }
        if matches!(
            command.as_deref(),
            Some("--cli-host" | "--desktop-prime" | "--desktop-look")
        ) {
            std::process::exit(8)
        }
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MessageBoxW(h: isize, text: *const u16, title: *const u16, flags: u32) -> i32;
        }
        let welcome: Vec<u16> = OsStr::new(t("青屿文件管理器", "FileSkiff"))
            .encode_wide()
            .chain(Some(0))
            .collect();
        let details: Vec<u16> = OsStr::new(&error).encode_wide().chain(Some(0)).collect();
        unsafe {
            MessageBoxW(0, details.as_ptr(), welcome.as_ptr(), 0x10);
        }
        std::process::exit(1);
    }
}

fn index_database(scopes: &[String]) -> PathBuf {
    let mut root = get_profile().join("Rust").join("Index");
    if !scopes.is_empty() {
        root = root.join("Scopes").join(scope_key(scopes));
    }
    root.join("files.db")
}

pub fn clean_path(path: &Path) -> String {
    let name = path.to_string_lossy();
    if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{unc}");
    }
    name.strip_prefix(r"\\?\").unwrap_or(&name).to_owned()
}

fn writes_files(req: &Request) -> bool {
    matches!(
        req.command.as_str(),
        "preview_save_text"
            | "picture_export"
            | "archive_create"
            | "archive_extract"
            | "update_install"
            | "new_folder"
            | "rename"
            | "batch_rename_apply"
            | "dissolve"
            | "paste"
            | "recycle"
            | "transfer"
            | "copy_retry"
            | "packages_remove"
    ) || (req.command == "background" && req.args["action"] != "status")
        || (req.command == "bin"
            && matches!(req.args["action"].as_str(), Some("restore" | "delete")))
        || (req.command == "shelf" && matches!(req.args["action"].as_str(), Some("copy" | "move")))
        || (req.command == "compare" && req.args["action"] == "sync")
        || (req.command == "operations"
            && matches!(
                req.args["action"].as_str(),
                Some("undo" | "redo" | "clear" | "dismiss")
            ))
        || (req.command == "integration"
            && matches!(req.args["action"].as_str(), Some("set" | "path")))
        || (req.command == "lan"
            && matches!(
                req.args["action"].as_str(),
                Some("send" | "receive" | "accept" | "phone" | "custom")
            ))
}

fn desktop(picker: Option<Arc<picker::Picker>>) -> Result<(), String> {
    let picking = picker.is_some();
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    let mut arguments = std::env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .peekable();
    let look = arguments.next_if(|s| s == "--desktop-look").is_some();
    let look_data = if look {
        let args = arguments.clone().collect::<Vec<_>>();
        if picking
            || args
                .chunks(2)
                .any(|a| a.len() != 2 || a[0] != "--index-root")
        {
            return Err("Invalid preview request".into());
        }
        Some(desktop_look::read()?)
    } else {
        None
    };
    let prepared = arguments.next_if(|s| s == "--desktop-prime").is_some();
    if prepared
        && (!automation::prime::parent()
            || picking
            || arguments
                .clone()
                .collect::<Vec<_>>()
                .chunks(2)
                .any(|a| a.len() != 2 || a[0] != "--index-root"))
    {
        return Err("Invalid desktop channel".into());
    }
    let mut _session = if prepared {
        None
    } else {
        Some(uninstall::Guard::desktop()?)
    };
    let open_monitor = arguments.next_if(|arg| arg == "--monitor-panel").is_some();
    let managed_hash = if arguments.peek().map(String::as_str) == Some("--quicker-sha256") {
        arguments.next();
        arguments
            .next()
            .filter(|s| s.len() == 64 && s.bytes().all(|x| x.is_ascii_hexdigit()))
    } else {
        None
    };
    let incoming = if arguments.peek().is_some_and(|a| a == "--cli-host") {
        Some(automation::startup().map_err(|e| e.message)?)
    } else {
        None
    };
    let background = incoming.as_ref().is_some_and(|r| r.background);
    let launch::Launch {
        tabs: mut initial,
        roots,
        maximized,
    } = if let Some(p) = &picker {
        p.launch()
    } else if let Some(request) = incoming.as_ref() {
        launch::Launch {
            tabs: request.targets.clone(),
            roots: request.roots.clone(),
            maximized: request.maximized,
        }
    } else {
        launch::parse(arguments)?
    };
    // Only an already enrolled, newer build within the very same Quicker
    // action may advance the command. Index scopes do not affect that binding.
    if prepared || look {
        initial.clear();
    }
    if !picking && !prepared && !look {
        path_entry::follow_quicker_update();
    }
    let mut storage = get_profile().join("Rust");
    if !roots.is_empty() {
        storage = storage.join("Scopes").join(scope_key(&roots));
    }
    fs::create_dir_all(&storage).map_err(|e| e.to_string())?;
    files::set_copy_storage(&storage);
    shelf::set_storage(&storage);
    let desktop_entry = if picking || look {
        None
    } else {
        packages::desktop::launcher(managed_hash.as_deref())
    };
    if desktop_entry.is_some() {
        let _ = taskbar_shell::set_process_id();
    }
    use tao::platform::windows::EventLoopBuilderExtWindows;
    let mut builder = EventLoopBuilder::<DesktopEvent>::with_user_event();
    let forward = Arc::new(std::sync::OnceLock::<EventLoopProxy<DesktopEvent>>::new());
    let listener = forward.clone();
    builder.with_msg_hook(move |message| {
        let msg = unsafe { &*message.cast::<windows_sys::Win32::UI::WindowsAndMessaging::MSG>() };
        if msg.message == background::SHOW_MONITOR
            && let Some(target) = listener.get()
        {
            let _ = target.send_event(DesktopEvent::MonitorOpen);
            return true;
        }
        false
    });
    let event_loop = builder.build();
    let proxy = event_loop.create_proxy();
    let _ = forward.set(proxy.clone());
    let ico = ico::IconDir::read(std::io::Cursor::new(include_bytes!(
        "../assets/FileSkiff.ico"
    )))
    .ok()
    .and_then(|i| {
        let decoded = i
            .entries()
            .iter()
            .min_by_key(|e| e.width().abs_diff(32))?
            .decode()
            .ok()?;
        Icon::from_rgba(
            decoded.rgba_data().to_vec(),
            decoded.width(),
            decoded.height(),
        )
        .ok()
    });
    let preferences = preferences::Preferences::new(
        storage.clone(),
        roots.is_empty() && (prepared || !initial.is_empty()),
    );
    let preferred = if prepared {
        startup::preference(&preferences.load().0)
    } else {
        preferences.initial_theme()
    };
    let window = WindowBuilder::new()
        .with_theme(preferred)
        .with_title(t("青屿", "FileSkiff"))
        .with_inner_size(if look {
            LogicalSize::new(940., 660.)
        } else if picking {
            LogicalSize::new(1060.0, 690.0)
        } else {
            LogicalSize::new(1240.0, 780.0)
        })
        .with_min_inner_size(if look {
            LogicalSize::new(480., 320.)
        } else {
            LogicalSize::new(760.0, 500.0)
        })
        .with_visible(false)
        .with_maximized(maximized || prepared)
        .with_window_icon(ico)
        .build(&event_loop)
        .map_err(|e| i18n::fmt!("无法打开窗口：{e}", "Could not open window: {e}"; e))?;
    if picking || look {
        picker::position_window(window.hwnd() as _);
    }
    // Explorer must see the relaunch contract on the very first visible frame.
    if let Some(path) = desktop_entry.as_deref() {
        let _ = taskbar_shell::configure_window(window.hwnd() as isize, path);
    }
    let mut palette = preferred.unwrap_or_else(|| window.theme());
    window.set_background_color(Some(startup::background(palette)));
    let automation = automation::Host::attach(
        window.hwnd() as isize,
        &roots,
        incoming,
        proxy.clone(),
        !picking && !prepared && !look,
    );
    let standby = Arc::new(background::Profile::new(
        storage.clone(),
        roots.clone(),
        desktop_entry.clone(),
    ));
    let model = Arc::new(Model::new(
        storage.clone(),
        preferences,
        Arc::clone(&standby),
        initial,
        Arc::clone(&automation),
        roots,
        window.hwnd(),
        proxy.clone(),
        picker,
    ));
    let closing = Arc::new(AtomicBool::new(false));
    let (jobs, pending) = mpsc::sync_channel::<Request>(80);
    // Decodes and archive views must not occupy all file management workers.
    let (preview_jobs, preview_pending) = mpsc::sync_channel::<Request>(8);
    let preview_pending = Arc::new(Mutex::new(preview_pending));
    let pending = Arc::new(Mutex::new(pending));
    let newest = Arc::new(Mutex::new(HashMap::<String, u64>::new()));
    let writing = Arc::new(AtomicUsize::new(0));
    for i in 0..6 {
        let writing = Arc::clone(&writing);
        let preview_lane = i >= 4;
        let closing = Arc::clone(&closing);
        let pending = if preview_lane {
            Arc::clone(&preview_pending)
        } else {
            Arc::clone(&pending)
        };
        let model = Arc::clone(&model);
        let newest = Arc::clone(&newest);
        let events = proxy.clone();
        std::thread::spawn(move || {
            loop {
                let req = pending.lock().expect("worker queue").recv();
                let Ok(req) = req else {
                    break;
                };
                if req.command == "shelf_drag" {
                    // Validate on a worker. Only the OLE drag loop belongs on the window's STA.
                    let event = match files::drag::prepare(&req.args) {
                        Ok(drag) => DesktopEvent::ShelfDrag(req.id, drag),
                        Err(error) => DesktopEvent::Reply(response(req.id, Err(error))),
                    };
                    let _ = events.send_event(event);
                    continue;
                }
                let stale = || {
                    if closing.load(Ordering::Acquire) && (preview_lane || writes_files(&req)) {
                        return true;
                    }
                    req.args
                        .get("slot")
                        .and_then(Value::as_str)
                        .is_some_and(|slot| {
                            newest
                                .lock()
                                .ok()
                                .and_then(|map| map.get(slot).copied())
                                .is_some_and(|latest| latest != req.id)
                        })
                };
                let mut superseded = stale();
                let obsolete = || Err(t("请求已更新。", "The request was superseded.").into());
                let mut result = if superseded {
                    obsolete()
                } else {
                    model.dispatch(&req, &stale, &events)
                };
                // A slow codec can finish after the selection has moved. Avoid
                // sending its large result to the UI, and release any media token.
                if !superseded && preview_lane && stale() {
                    if let Ok(data) = &result {
                        if let Some(uri) = data["uri"]
                            .as_str()
                            .or_else(|| data["preview"]["uri"].as_str())
                        {
                            previews::release_media(uri);
                        }
                    }
                    result = obsolete();
                    superseded = true;
                }
                if writes_files(&req) {
                    writing.fetch_sub(1, Ordering::AcqRel);
                }
                let mut reply = response(req.id, result);
                if superseded {
                    reply["code"] = json!("superseded");
                } else if preview_lane
                    && reply["error"].is_string()
                    && reply["error"] == previews::worker::timed_out()
                {
                    reply["code"] = json!("preview_timeout");
                }
                if preview_lane || req.command == "compare" {
                    preview_reply::deliver(
                        req.id,
                        req.command == "preview_assets",
                        reply,
                        &events,
                        &stale,
                    );
                } else {
                    let _ = events.send_event(DesktopEvent::Reply(reply));
                }
            }
        });
    }
    let mut template = startup::document(palette);
    if look {
        template = template.replacen("<html ", "<html data-desktop-look ", 1);
    }
    if prepared {
        template = template.replacen("<html ", "<html data-desktop-warm ", 1);
    }
    let view_shell = template
        .replace(
            "<!--QINGYU_STYLE-->",
            &format!(
                "<style>{}</style>",
                [
                    include_str!("../ui/style.css"),
                    include_str!("../ui/search.css"),
                    include_str!("../ui/about.css"),
                    include_str!("../ui/grid.css"),
                    include_str!("../ui/infotip.css"),
                    include_str!("../ui/preview.css"),
                    include_str!("../ui/picture.css"),
                    include_str!("../ui/picture_editor.css"),
                    include_str!("../ui/pdf.css"),
                    include_str!("../ui/office.css"),
                    include_str!("../ui/compare.css"),
                    include_str!("../ui/recycle.css"),
                    include_str!("../ui/bin.css"),
                    include_str!("../ui/archive.css"),
                    include_str!("../ui/batch_rename.css"),
                    include_str!("../ui/monitor.css"),
                    include_str!("../ui/lan.css"),
                    include_str!("../ui/integration.css"),
                    include_str!("../ui/operations.css"),
                    include_str!("../ui/copy.css"),
                    include_str!("../ui/settings.css"),
                    include_str!("../ui/shortcuts.css"),
                    include_str!("../ui/background.css"),
                    include_str!("../ui/command_help.css"),
                    include_str!("../ui/welcome.css"),
                    include_str!("../ui/shelf.css"),
                    include_str!("../ui/picker.css"),
                    include_str!("../ui/recent.css"),
                ]
                .join("\n")
            ),
        )
        .replace(
            "<!--QINGYU_SCRIPT-->",
            &[
                include_str!("../ui/i18n.js"),
                include_str!("../ui/search_filters.js"),
                include_str!("../ui/app.js"),
                include_str!("../ui/shortcuts.js"),
                include_str!("../ui/background.js"),
                include_str!("../ui/recycle.js"),
                include_str!("../ui/bin.js"),
                include_str!("../ui/picture_editor.js"),
                include_str!("../ui/picture.js"),
                include_str!("../ui/pdf.js"),
                include_str!("../ui/office.js"),
                include_str!("../ui/sheet.js"),
                include_str!("../ui/word.js"),
                include_str!("../ui/preview.js"),
                include_str!("../ui/desktop_preview.js"),
                include_str!("../ui/archive.js"),
                include_str!("../ui/batch_rename.js"),
                include_str!("../ui/monitor.js"),
                include_str!("../ui/about.js"),
                include_str!("../ui/lan.js"),
                include_str!("../ui/command_help.js"),
                include_str!("../ui/integration.js"),
                include_str!("../ui/settings.js"),
                include_str!("../ui/welcome.js"),
                include_str!("../ui/operations.js"),
                include_str!("../ui/copy.js"),
                include_str!("../ui/shelf.js"),
                include_str!("../ui/recent.js"),
                include_str!("../ui/compare.js"),
                include_str!("../ui/picker.js"),
                include_str!("../ui/actions.js"),
                include_str!("../ui/infotip.js"),
            ]
            .iter()
            .map(|script| format!("<script>{script}\n;</script>"))
            .collect::<String>(),
        );
    let mut context = WebContext::new(Some(storage.join("WebView")));
    let drop_proxy = proxy.clone();
    let shutdown_proxy = proxy.clone();
    let ipc_closing = closing.clone();
    let ipc_preferences = Arc::clone(&model.preferences);
    let queued = Arc::clone(&writing);
    let maintenance = Mutex::new((!picking && !look).then_some((managed_hash, desktop_entry)));
    let thumbnails = thumbnails::ThumbnailService::new();
    let media = previews::MediaService::new(Arc::clone(&closing));
    let web=WebViewBuilder::new_with_web_context(&mut context)
        .with_background_color(startup::background(palette))
        .with_visible(!prepared)
        .with_focused(!background && !prepared)
        .with_autoplay(true)
        .with_asynchronous_custom_protocol(BROWSER_SCHEME.into(),move |_, request, responder| {
            if request.uri().path().starts_with("/preview-media/") {
                media.submit(request, responder);
                return;
            }
            let page = request.uri().path()=="/" || request.uri().path()=="/index.html";
            let response = wry::http::Response::builder().status(if page {200}else{404})
                .header("Content-Type","text/html; charset=utf-8")
                .header("Content-Security-Policy","default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src 'self' data:; font-src data:; media-src 'self'; frame-src 'self';")
                .body(if page { std::borrow::Cow::Owned(view_shell.as_bytes().to_vec()) } else { std::borrow::Cow::Borrowed(&[] as &[u8]) })
                .expect("static response headers");
            responder.respond(response);
        })
        .with_url("qingyu://app/index.html")
        .with_navigation_handler(|url| url == "http://qingyu.app/index.html" || url == "qingyu://app/index.html")
        .with_new_window_req_handler(|_,_| NewWindowResponse::Deny)
        .with_devtools(false)
        .with_ipc_handler(move |message| {
            if ipc_closing.load(Ordering::Acquire) { return; }
            let raw = message.body();
            let origin = message.uri().host().unwrap_or_default();
            if !["qingyu.app","app"].contains(&origin) { return; }
            let req = match parse_request(raw) {
                Ok(request) => request,
                Err((id, error)) => {
                    let _ = proxy.send_event(DesktopEvent::Reply(response(id, Err(error.into()))));
                    return;
                }
            };
            if let Some(data)=&look_data {
                match req.command.as_str(){
                    "desktop_look_data"=>{let _=proxy.send_event(DesktopEvent::Reply(response(req.id,Ok(data.clone()))));return;}
                    "desktop_look_close"=>{let _=proxy.send_event(DesktopEvent::LookEnd);return;}
                    "save_state"|"window_context"|"recent"|"search"|"background"|"monitor"|"integration"|"operations"=>{
                        let _=proxy.send_event(DesktopEvent::Reply(response(req.id,Ok(Value::Null))));
                        return;
                    }
                    _=>()
                }
            }
            if picking {
                if req.command == "picker_cancel" {
                    let _=proxy.send_event(DesktopEvent::Picked(None));
                    return;
                }
                if matches!(req.command.as_str(),"save_state"|"window_context")
                    || (req.command=="recent" && req.args["action"]=="record") {
                    let _=proxy.send_event(DesktopEvent::Reply(response(req.id,Ok(Value::Null))));
                    return;
                }
                // A picker must not install itself or change the file manager's session.
                if (writes_files(&req) && req.command!="new_folder")
                    || matches!(req.command.as_str(),"uninstall"|"open"|"new_window"|"terminal"|"shelf_drag"|"background"|"monitor"|"integration"|"packages_remove"|"lan"|"update_install"|"cli_result")
                    || (req.command=="shelf" && !matches!(req.args["action"].as_str(),Some("status"|"check"|"add"))) {
                    let _=proxy.send_event(DesktopEvent::Reply(response(req.id,Err(t("选择文件时无法执行该操作。","This command is unavailable while picking files.").into()))));
                    return;
                }
            }
            if req.command == "save_state" { ipc_preferences.note(req.id, &req.args); }
            if req.command == "uninstall" {
                let _ = proxy.send_event(DesktopEvent::StartUninstall(req.id));
                return;
            }
            if prepared && req.command=="desktop_prepared" {
                let _=proxy.send_event(DesktopEvent::Reply(response(req.id,Ok(Value::Null))));
                let _=proxy.send_event(DesktopEvent::DesktopPrepared);
                return;
            }
            if req.command == "ready" {
                let _=proxy.send_event(DesktopEvent::Present);
                automation.ready();
                if open_monitor {let _=proxy.send_event(DesktopEvent::MonitorOpen);}
                if let Some((hash, launcher)) = maintenance.lock().ok().and_then(|mut value| value.take()) {
                    let worker = Arc::clone(&standby);
                    let _ = std::thread::Builder::new().name("fileskiff-after-start".into()).spawn(move || {
                        // Publish the receipt first, then bind Win+E without
                        // waiting for Shell link migration or old-package scans.
                        let sweep = packages::desktop::maintenance(hash, launcher);
                        worker.resume();
                        if let Some(check) = sweep { check(); }
                    });
                }
                let _ = proxy.send_event(DesktopEvent::Reply(response(req.id, Ok(Value::Null))));
                return;
            }
            if req.command == "thumbnails" {
                let id = req.id;
                let preview_proxy = proxy.clone();
                if let Err(error) = thumbnails.submit(req.args, move |result| {
                    let _ = preview_proxy.send_event(DesktopEvent::Reply(response(id, result)));
                }) {
                    let _ = proxy.send_event(DesktopEvent::Reply(response(id, Err(error))));
                }
                return;
            }
            if req.command == "pick_folder" {
                let initial = text(&req.args, "path").unwrap_or("").to_owned();
                let _ = proxy.send_event(DesktopEvent::PickFolder(req.id, initial));
                return;
            }
            if req.command == "language" {
                let result = if req.args["language"].as_str().is_some_and(i18n::select) {
                    standby.language_changed();
                    Ok(i18n::ui())
                } else {
                    Err(t("语言", "Language").to_owned())
                };
                let _ = proxy.send_event(DesktopEvent::Reply(response(req.id, result)));
                return;
            }
            if req.command == "appearance" {
                let theme = if flag(&req.args, "dark") {
                    tao::window::Theme::Dark
                } else {
                    tao::window::Theme::Light
                };
                let _ = proxy.send_event(DesktopEvent::Theme(theme));
                let _ = proxy.send_event(DesktopEvent::Reply(response(req.id, Ok(Value::Null))));
                return;
            }
            if req.command=="caption" {
                if let Ok(label)=text(&req.args,"text") { let _=proxy.send_event(DesktopEvent::Caption(label.chars().take(160).collect())); }
                let _=proxy.send_event(DesktopEvent::Reply(response(req.id,Ok(Value::Null))));
                return;
            }
            if let Some(slot)=req.args.get("slot").and_then(Value::as_str).filter(|s| s.len()<40) {
                if let Ok(mut current)=newest.lock() { current.insert(slot.to_owned(),req.id); }
            }
            // The new slot ID also invalidates a preview that is still queued.
            if req.command == "copy_status" {
                let _=proxy.send_event(DesktopEvent::Reply(response(req.id,files::copy_status(&req.args))));
                return;
            }
            if req.command == "preview_cancel" {
                if req.args["slot"] == "preview-compat" { previews::worker::stop_player(); }
                let _=proxy.send_event(DesktopEvent::Reply(response(req.id,Ok(Value::Null))));
                return;
            }
            let id=req.id;
            let writing= writes_files(&req);
            if writing { queued.fetch_add(1,Ordering::AcqRel); }
            let queue=match req.command.as_str() {
                "preview"|"shortcut_location"|"preview_transcode"|"preview_compat"|"preview_assets"|"picture_detail"|"picture_copy"|"picture_export"|"pdf_page"|"pdf_find"|"pdf_text"|"sheet_page"|"sheet_find"|
                "archive_preview"|"archive_list"|"archive_unlock"=>&preview_jobs,
                _=>&jobs,
            };
            if queue.try_send(req).is_err() {
                if writing {queued.fetch_sub(1,Ordering::AcqRel);}
                let _=proxy.send_event(DesktopEvent::Reply(response(id,Err(t("文件操作较多，请稍后重试。", "Too many file operations. Try again shortly.").into()))));
            }
        })
        .with_drag_drop_handler(move |event| {
            if let DragDropEvent::Drop {paths,position} = event {
                let paths:Vec<String>=paths.iter().map(|p| clean_path(p)).collect();
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};
                // Read the modifier while processing the drop, before the WebView callback.
                let from_shelf=files::drag::active();
                let copy_here=unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
                let _=drop_proxy.send_event(DesktopEvent::ExternalDrop(json!({"paths":paths,"x":position.0,"y":position.1,"ctrlKey":copy_here,"shelfSource":from_shelf})));
            }
            true
        })
        .build(&window).map_err(|e| i18n::fmt!("无法初始化 Windows WebView2：{e}", "Could not initialize WebView2: {e}"; e))?;
    // Do not show the empty native control during WebView2 initialization.
    // The JS boot notification does not depend on animation frames. Give
    // slow or failed page loads a visible window even without that message.
    if prepared || maximized {
        startup::size_for_maximize(&window, &web);
    }
    let mut idle = prepared;
    let mut announced = false;
    let prepare_by = Instant::now() + Duration::from_secs(15);
    let mut reveal_by = (!prepared).then(|| Instant::now() + Duration::from_secs(2));
    let mut close_deadline = None;
    event_loop.run(move |event, _, flow| {
        // Keep pumping window messages during shutdown. No new file commands
        // or preview replies are accepted after an explicit close.
        if let Some(deadline) = close_deadline {
            *flow = if matches!(event, Event::UserEvent(DesktopEvent::ShutdownComplete))
                || Instant::now() >= deadline
            {
                ControlFlow::Exit
            } else {
                ControlFlow::WaitUntil(deadline)
            };
            return;
        }
        if idle {
            if !announced && Instant::now() >= prepare_by {
                *flow = ControlFlow::Exit;
                return;
            }
            match &event {
                Event::UserEvent(DesktopEvent::DesktopPrepared) if !announced => {
                    announced = true;
                    // Keep the controller hidden until a real request. Painting
                    // a blank maximized surface here retains extra GPU buffers.
                    automation::prime::low_memory(&web, true);
                    let tx = shutdown_proxy.clone();
                    if std::thread::Builder::new()
                        .name("fileskiff-claim".into())
                        .spawn(move || {
                            use std::io::Write;
                            let mut stdout = std::io::stdout();
                            let request = stdout
                                .write_all(b"+")
                                .and_then(|_| stdout.flush())
                                .ok()
                                .and_then(|_| automation::startup().ok())
                                .map(Box::new);
                            let _ = tx.send_event(DesktopEvent::DesktopClaim(request));
                        })
                        .is_err()
                    {
                        *flow = ControlFlow::Exit;
                        return;
                    }
                }
                Event::UserEvent(DesktopEvent::DesktopClaim(Some(req)))
                    if announced
                        && req.roots == model.scopes
                        && automation::prime::eligible(req) =>
                {
                    let Ok(guard) = uninstall::Guard::desktop() else {
                        *flow = ControlFlow::Exit;
                        return;
                    };
                    _session = Some(guard);
                    model
                        .automation
                        .claim((**req).clone(), &model.scopes, shutdown_proxy.clone());
                    idle = false;
                    reveal_by = Some(Instant::now() + Duration::from_secs(2));
                    startup::size_for_maximize(&window, &web);
                    automation::prime::low_memory(&web, false);
                    let _ = web.set_visible(true);
                    let _ = web.evaluate_script("window.fileSkiffActivate()");
                }
                Event::UserEvent(DesktopEvent::DesktopClaim(_))
                | Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } => {
                    *flow = ControlFlow::Exit;
                    return;
                }
                _ => (),
            }
        }
        if let Some(deadline) = reveal_by
            && (matches!(
                &event,
                Event::UserEvent(
                    DesktopEvent::Present | DesktopEvent::MonitorOpen | DesktopEvent::Automation(_)
                )
            ) || Instant::now() >= deadline)
        {
            startup::show(&window, background);
            if prepared {
                let _ = web.focus();
            }
            reveal_by = None;
        }
        *flow = if idle && !announced {
            ControlFlow::WaitUntil(prepare_by)
        } else {
            reveal_by.map_or(ControlFlow::Wait, ControlFlow::WaitUntil)
        };
        if look
            && matches!(
                &event,
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } | Event::UserEvent(DesktopEvent::LookEnd)
            )
        {
            closing.store(true, Ordering::Release);
            previews::worker::stop_player();
            window.set_visible(false);
            *flow = ControlFlow::Exit;
            return;
        }
        if picking
            && matches!(
                &event,
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                } | Event::UserEvent(DesktopEvent::Picked(_))
            )
        {
            closing.store(true, Ordering::Release);
            if let Some(index) = model.index.get() {
                index.request_stop();
            }
            previews::worker::stop_player();
            window.set_visible(false);
            if let Event::UserEvent(DesktopEvent::Picked(Some(result))) = event {
                picker::finish(&result["paths"]);
            }
            picker::cancel();
        }
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
            | Event::UserEvent(DesktopEvent::StartUninstall(_)) => {
                let task_active = writing.load(Ordering::Acquire) != 0 || model.lan.is_active();
                if let Event::UserEvent(DesktopEvent::StartUninstall(id)) = event {
                    let result = if task_active {
                        Err(t(
                            "请先完成或取消正在进行的操作。",
                            "Finish or cancel active tasks first.",
                        )
                        .into())
                    } else {
                        uninstall::open()
                    };
                    if let Err(error) = result {
                        let reply = response(id, Err(error));
                        let _ = web.evaluate_script(&format!("window.qingyuReceive?.({reply})"));
                        return;
                    }
                } else if task_active && !uninstall::confirm_close(window.hwnd()) {
                    model.standby.cancel_exit();
                    return;
                }
                taskbar_shell::clear_window(window.hwnd() as isize);
                automation::unregister(window.hwnd() as isize);
                closing.store(true, Ordering::Release);
                files::compare::cancel_active();
                files::cancel_copies();
                // Collect even edits whose debounce timer has yet to fire.
                let (snapshot, final_state) = mpsc::channel();
                let _ = web.evaluate_script_with_callback(
                    "window.qingyuBeforeClose?.() ?? null",
                    move |value| {
                        let _ = snapshot.send(value);
                    },
                );
                if let Some(index) = model.index.get() {
                    index.request_stop();
                }
                previews::worker::stop_player();
                // Let an update already committing its verified file finish.
                model.updater.cancel();
                let worker = Arc::clone(&model);
                let finished = shutdown_proxy.clone();
                let active_writes = Arc::clone(&writing);
                let copy_deadline = Instant::now() + Duration::from_millis(2400);
                let cleanup = std::thread::Builder::new()
                    .name("fileskiff-shutdown".into())
                    .spawn(move || {
                        let _ = worker.publish_context(u64::MAX, None);
                        worker.preferences.finish(final_state);
                        // A job may have started just before its cancellation flag was set.
                        // Keep the dispatcher responsive while a staged copy rolls back.
                        while (active_writes.load(Ordering::Acquire) != 0 || files::copies_active())
                            && Instant::now() < copy_deadline
                        {
                            files::cancel_copies();
                            files::compare::cancel_active();
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        worker.lan.shutdown();
                        let _ = finished.send_event(DesktopEvent::ShutdownComplete);
                    });
                if cleanup.is_err() {
                    *flow = ControlFlow::Exit;
                } else {
                    // A stalled device or a tray callback must not leave a
                    // closed window resident forever.
                    let deadline = Instant::now() + Duration::from_secs(3);
                    close_deadline = Some(deadline);
                    *flow = ControlFlow::WaitUntil(deadline);
                }
            }
            Event::UserEvent(DesktopEvent::UpdateProgress(received, total)) => {
                let _ = web.evaluate_script(&format!(
                    "window.FileSkiffAbout?.progress({received}, {total})"
                ));
            }
            Event::UserEvent(DesktopEvent::BinProgress(progress)) => {
                if let Ok(args) = serde_json::to_string(&progress) {
                    let _ =
                        web.evaluate_script(&format!("window.FileSkiffBin?.progress(...{args})"));
                }
            }
            Event::UserEvent(DesktopEvent::Reply(data)) => {
                let _ = web.evaluate_script(&format!("window.qingyuReceive?.({data})"));
            }
            Event::WindowEvent {
                event: WindowEvent::Focused(true),
                ..
            } if !picking => automation::focused(window.hwnd() as isize),
            Event::UserEvent(DesktopEvent::Automation(request)) => {
                if !request.background {
                    // A third-party window manager may have hidden/minimized the
                    // native HWND independently of Tao's cached window flags.
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        IsIconic, IsWindowVisible, SW_MAXIMIZE, SW_RESTORE, SW_SHOW,
                        SetForegroundWindow, ShowWindow,
                    };
                    let hwnd = window.hwnd() as _;
                    unsafe {
                        if request.maximized {
                            ShowWindow(hwnd, SW_MAXIMIZE);
                        } else if IsIconic(hwnd) != 0 {
                            ShowWindow(hwnd, SW_RESTORE);
                        } else if IsWindowVisible(hwnd) == 0 {
                            ShowWindow(hwnd, SW_SHOW);
                        }
                        SetForegroundWindow(hwnd);
                    }
                    window.set_focus();
                }
                if let Ok(payload) = serde_json::to_string(&request) {
                    let _ = web.evaluate_script(&format!("window.fileSkiffCommand?.({payload});"));
                }
            }
            Event::UserEvent(DesktopEvent::FilesChanged) => {
                let _ = web.evaluate_script("window.qingyuChanged?.()");
            }
            Event::UserEvent(DesktopEvent::ShelfChanged) => {
                let _ = web.evaluate_script("window.FileSkiffShelf?.changed()");
            }
            Event::UserEvent(DesktopEvent::ExternalDrop(data)) => {
                let _ = web.evaluate_script(&format!("window.qingyuDrop?.({data})"));
            }
            Event::UserEvent(DesktopEvent::ShelfDrag(id, drag)) => {
                let reply = response(id, drag.start(window.hwnd() as _));
                let _ = web.evaluate_script(&format!("window.qingyuReceive?.({reply})"));
            }
            Event::UserEvent(DesktopEvent::Caption(data)) => window.set_title(&data),
            Event::UserEvent(DesktopEvent::Theme(theme)) if theme != palette => {
                palette = theme;
                window.set_theme(Some(theme));
                let color = startup::background(theme);
                window.set_background_color(Some(color));
                let _ = web.set_background_color(color);
            }
            Event::UserEvent(DesktopEvent::PickFolder(id, initial)) => {
                let reply = response(
                    id,
                    files::choose_folder(window.hwnd(), &initial).map(|p| json!(p)),
                );
                let _ = web.evaluate_script(&format!("window.qingyuReceive?.({reply})"));
            }
            Event::UserEvent(DesktopEvent::Prepared(script, ack)) => {
                let _ = web.evaluate_script_with_callback(&script, move |value| {
                    let _ = ack.send(value == "true");
                });
            }
            Event::UserEvent(DesktopEvent::MonitorOpen) => {
                window.set_minimized(false);
                window.set_visible(true);
                window.set_focus();
                let _ = web.evaluate_script("window.QingyuMonitor?.show()");
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn status_queries_do_not_block_close_or_uninstall() {
        let busy = |command: &str, action: &str| {
            writes_files(&Request {
                id: 1,
                command: command.to_owned(),
                args: json!({"action":action}),
            })
        };
        for key in [
            "command_help",
            "background",
            "integration",
            "operations",
            "copy_failures",
            "compare",
            "pdf_page",
            "pdf_find",
            "pdf_text",
            "sheet_page",
            "sheet_find",
            "shelf",
            "lan",
            "preview",
            "search",
        ] {
            assert!(!busy(key, "status"), "{key}");
        }
        assert!(!busy("bin", "list"));
        assert!(!busy("lan", "phone_help"));
        for (key, action) in [
            ("bin", "restore"),
            ("bin", "delete"),
            ("background", "winE"),
            ("integration", "path"),
            ("integration", "set"),
            ("operations", "undo"),
            ("operations", "dismiss"),
            ("copy_retry", ""),
            ("compare", "sync"),
            ("lan", "receive"),
            ("shelf", "copy"),
            ("shelf", "move"),
            ("preview_save_text", ""),
            ("picture_export", ""),
        ] {
            assert!(busy(key, action), "{key}");
        }
    }
}
