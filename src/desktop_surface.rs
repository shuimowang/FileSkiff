//! The resident supervises a native desktop child and a transparent
//! per-pixel input surface. No renderer process is needed for the desktop.
mod empty;
mod initial;
mod native;
mod searches;
use crate::{
    background::surface,
    desktop_data, desktop_host, files,
    i18n::{self, t},
    previews,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use tao::{
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::windows::EventLoopBuilderExtWindows,
};

type Result<T> = std::result::Result<T, String>;
type Proxy = EventLoopProxy<Signal>;

enum Signal {
    Weather(Box<crate::weather::schedule::Response>),
    Matches(searches::Page),
    BinProgress(files::bin::Progress),
    Reply(Value),
    Toggle,
    Background(isize, usize, isize),
    Summon(isize, isize),
    Reload,
    Dirty,
    Drop(Value),
    Drag(u64, files::drag::Prepared),
}
fn invalid() -> String {
    t("请求格式无效。", "Invalid request.").into()
}
fn open_browser(path: Option<(&str, bool)>, roots: &[String]) -> Result<()> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.args(["--gpui", "--desktop-entry"]);
    if let Some((path, select)) = path {
        cmd.arg(if select { "--select" } else { "--open" })
            .arg(path);
    } else {
        cmd.arg("--desktop-bin");
    }
    for root in roots {
        cmd.arg("--index-root").arg(root);
    }
    let child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(child.id());
    }
    Ok(())
}
fn start_folder(path: &str, select: bool, roots: &[String]) -> Result<()> {
    if !Path::new(path).is_absolute() {
        return Err(invalid());
    }
    crate::automation::open_from_desktop(path, select, roots)
}
fn drop_files(args: &Value) -> Result<Value> {
    let paths = crate::strings(args, "paths")?;
    let destination = crate::text(args, "path")?;
    if paths.is_empty() || paths.len() > 20000 || !Path::new(destination).is_absolute() {
        return Err(invalid());
    }
    if args.get("shelf").is_some() && args["mode"] != "copy" {
        return Err(invalid());
    }
    let _sources = crate::shelf::hold(args, &paths)?;
    let moving = match crate::text(args, "mode")? {
        "copy" => false,
        "move" => true,
        "auto" => {
            // A directory junction can cross a volume without a change of drive letter.
            // If any volume identity is unavailable, keep the source files.
            let target = std::fs::canonicalize(destination)
                .ok()
                .and_then(|p| files::identity::inspect(&p));
            target.is_some_and(|v| {
                paths.iter().all(|p| {
                    files::identity::inspect(Path::new(p))
                        .is_some_and(|source| v.volume == source.volume)
                })
            })
        }
        _ => return Err(invalid()),
    };
    let result = files::transfer(&paths, destination, moving)?;
    Ok(json!({"moved":moving,"targets":result}))
}
fn bin_status() -> Result<Value> {
    use windows_sys::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let _apt = crate::thumbnails::Apartment::new().map_err(|e| e.to_string())?;
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    let count = if unsafe { SHQueryRecycleBinW(std::ptr::null(), &mut info) } >= 0 {
        Some(info.i64NumItems)
    } else {
        None
    };
    Ok(json!({"count":count,"image":previews::recycle_bin_icon(count.unwrap_or(0)>0)}))
}

fn invoke(a: &Value, roots: &[String]) -> Result<Value> {
    let kind = crate::text(a, "kind")?;
    let data = crate::text(a, "data")?;
    if data.contains('\0') {
        return Err(invalid());
    }
    let shelf = a.get("shelf").is_some();
    if shelf {
        let paths = if kind == "text" {
            data.split("\r\n").map(str::to_owned).collect()
        } else {
            vec![data.to_owned()]
        };
        // A target application may need write access as soon as it starts.
        drop(crate::shelf::hold(a, &paths)?);
    }
    match kind {
        "text" => files::copy_text(data)?,
        "locate" => start_folder(data, true, roots)?,
        "folder" => start_folder(data, false, roots)?,
        "file" => {
            let path = Path::new(data);
            if !path.is_absolute() {
                return Err(invalid());
            }
            if path.is_dir() {
                start_folder(data, false, roots)?;
            } else if files::shortcut::is_link(path)
                && let Some(folder) = previews::linked_directory(path)
            {
                start_folder(&folder, false, roots)?;
            } else if shelf {
                // Shelf commands never offer to recycle even a broken shortcut.
                files::open(data)?;
            } else if files::shortcut::open(data, 0)? {
                return Ok(json!({"shortcutRecycled":true}));
            }
        }
        "properties" => files::show_properties(data)?,
        _ => return Err(invalid()),
    };
    Ok(Value::Null)
}

fn prepare_drag(args: &Value) -> Result<files::drag::Prepared> {
    if args.get("shelf").is_some() {
        files::drag::prepare(args)
    } else {
        files::drag::desktop(&crate::strings(args, "paths")?)
    }
}

fn copy_files(args: &Value) -> Result<Value> {
    let cut = args["cut"] == true;
    if cut && args.get("shelf").is_some() {
        return Err(invalid());
    }
    let paths = crate::strings(args, "paths")?;
    let _sources = crate::shelf::hold(args, &paths)?;
    files::copy_file_paths(&paths, cut)?;
    Ok(Value::Null)
}

struct Watches {
    changed: Arc<std::sync::atomic::AtomicBool>,
    watcher: Option<RecommendedWatcher>,
    paths: HashSet<PathBuf>,
}
impl Watches {
    fn new(storage: &Path, proxy: Proxy) -> Self {
        let root = storage.to_owned();
        let changed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let dirty = changed.clone();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                if let Ok(e) = result {
                    if matches!(e.kind, notify::EventKind::Access(_)) {
                        return;
                    }
                    if !e.paths.is_empty()
                        && e.paths.iter().all(|p| {
                            p.parent() == Some(&root)
                                && p.file_name().is_none_or(|s| s != desktop_data::FILE_NAME)
                        })
                    {
                        return;
                    }
                }
                // One pending wake-up per listing, even if a downloader
                // writes the file in thousands of small chunks.
                if !dirty.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    let _ = proxy.send_event(Signal::Dirty);
                }
            })
            .ok();
        if let Some(w) = &mut watcher {
            let _ = w.watch(storage, RecursiveMode::NonRecursive);
        }
        Self {
            changed,
            watcher,
            paths: Default::default(),
        }
    }
    fn update(&mut self, items: &Value) {
        let Some(w) = &mut self.watcher else { return };
        let mut next = HashSet::new();
        for path in items["desktopPaths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .chain(
                items["groups"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|g| g["path"].as_str()),
            )
            .filter(|p| !p.is_empty())
            .take(80)
        {
            next.insert(PathBuf::from(path));
        }
        for path in self.paths.difference(&next) {
            let _ = w.unwatch(path);
        }
        next.retain(|path| {
            self.paths.contains(path) || w.watch(path, RecursiveMode::NonRecursive).is_ok()
        });
        self.paths = next;
    }
}

fn queue(root: PathBuf, roots: Vec<String>, proxy: Proxy) -> mpsc::SyncSender<Value> {
    let (tx, rx) = mpsc::sync_channel::<Value>(48);
    thread::spawn(move || {
        let mut watch = Watches::new(&root, proxy.clone());
        let mut pins = searches::Pins::default();
        let mut prepared = initial::prepare(&root, &mut watch);
        let recycle = Arc::new(empty::EmptyBin::default());
        let mut preview: Option<async_channel::Sender<crate::desktop_look::Selection>> = None;
        for args in rx {
            let id = args["id_"].as_u64().unwrap_or(0);
            let reply = |data| Signal::Reply(crate::response(id, data));
            let cmd = args["op"].as_str().unwrap_or_default().to_owned();
            if cmd == "previewSelection" {
                let mut selection = crate::desktop_look::Selection { args, reply: None };
                if id != 0 {
                    let proxy = proxy.clone();
                    selection.reply = Some(Box::new(move |result| {
                        let _ = proxy.send_event(Signal::Reply(crate::response(id, result)));
                    }));
                }
                if let Some(sender) = &preview {
                    let _ = sender.force_send(selection);
                }
                continue;
            }
            if args.get("shelf").is_some()
                && !matches!(
                    cmd.as_str(),
                    "run" | "preview" | "copy" | "drag" | "transfer"
                )
            {
                let _ = proxy.send_event(reply(Err(invalid())));
                continue;
            }
            let event = match cmd.as_str() {
                "data" => {
                    // Reset before I/O so a write during enumeration always
                    // gets a subsequent pass. An ack-only save is not a pass.
                    let dirty = args["action"] == "list"
                        && watch
                            .changed
                            .swap(false, std::sync::atomic::Ordering::AcqRel);
                    let result = match prepared.take() {
                        Some(state) if args["action"] == "list" && !dirty => Ok(state),
                        _ => desktop_data::request(&root, &args),
                    };
                    if let Ok(value) = &result
                        && value["groups"].is_array()
                    {
                        watch.update(value);
                        pins.update(value, &roots, &proxy);
                    }
                    reply(result)
                }
                "refreshSearches" => {
                    pins.refresh();
                    continue;
                }
                "turnSearch" => {
                    pins.turn(&args);
                    continue;
                }
                "mappingTrial" => reply(crate::native_picker::mapping_trial(
                    &roots,
                    args["windowId"].as_str(),
                )),
                "hoverFolder" | "shortcutHint" | "prompt" | "choose" | "run" | "icons" | "copy"
                | "drag" | "weatherSource" | "folder" | "transfer" | "rename" | "newFolder"
                | "paste" | "recycle" | "binStatus" | "openBin" | "preview" | "binPrepare"
                | "binCommit" | "binDiscard" => {
                    let feed = (cmd == "preview").then(|| {
                        let (tx, rx) = async_channel::bounded(1);
                        preview = Some(tx);
                        rx
                    });
                    let recycle = Arc::clone(&recycle);
                    let proxy = proxy.clone();
                    let roots = roots.clone();
                    let worker = thread::Builder::new()
                        .name("fileskiff-desktop-item".into())
                        .spawn(move || {
                            let response = match cmd.as_str() {
                                "hoverFolder" => desktop_data::hover_folder(&args),
                                "shortcutHint" => Ok(args["path"]
                                    .as_str()
                                    .and_then(crate::infotip::shortcut_target)
                                    .map(Value::String)
                                    .unwrap_or_default()),
                                "prompt" => native::prompt(&args),
                                "weatherSource" => files::shell_open(
                                    std::ffi::OsStr::new(crate::weather::PROVIDER.url()),
                                    None,
                                )
                                .map(|_| Value::Null),
                                "choose" => native::choose(&args, &roots),
                                "run" => invoke(&args, &roots),
                                "transfer" => drop_files(&args),
                                "openBin" => open_browser(None, &roots).map(|_| Value::Null),
                                "binStatus" => bin_status(),
                                "binPrepare" | "binCommit" | "binDiscard" => {
                                    // Scoped previews should never clear the real system bin.
                                    if !roots.is_empty() {
                                        Err(invalid())
                                    } else {
                                        recycle.request(&args, &proxy)
                                    }
                                }
                                "preview" => crate::desktop_look::run(&args, &roots, feed),
                                "icons" => previews::icons(&args),
                                "rename" | "newFolder" => (|| {
                                    let path = crate::text(&args, "path")?;
                                    let name = crate::text(&args, "name")?;
                                    if cmd == "rename" {
                                        files::rename(path, name)
                                    } else {
                                        files::new_folder(path, name)
                                    }
                                    .map(Value::String)
                                })(),
                                "paste" => crate::text(&args, "path")
                                    .and_then(files::paste)
                                    .map(|v| json!(v)),
                                "recycle" => crate::strings(&args, "paths")
                                    .and_then(|paths| files::recycle(&paths, None)),
                                "copy" => copy_files(&args),
                                "folder" => files::choose_folder(
                                    args["owner"].as_i64().unwrap_or(0) as isize,
                                    "",
                                )
                                .map(|v| json!(v)),
                                _ => match prepare_drag(&args) {
                                    Ok(drag) => {
                                        let _ = proxy.send_event(Signal::Drag(id, drag));
                                        Ok(Value::Null)
                                    }
                                    Err(e) => Err(e),
                                },
                            };
                            let _ = proxy.send_event(Signal::Reply(crate::response(id, response)));
                        });
                    if let Err(e) = worker {
                        reply(Err(e.to_string()))
                    } else {
                        continue;
                    }
                }
                _ => reply(Err(invalid())),
            };
            if proxy.send_event(event).is_err() {
                break;
            }
        }
    });
    tx
}

pub(crate) fn run(args: Vec<String>) -> Result<()> {
    let mut args = args.into_iter();
    let owner = args
        .next()
        .and_then(|x| x.parse::<isize>().ok())
        .ok_or_else(invalid)?;
    let raw: Vec<String> = args.collect();
    if !raw
        .chunks(2)
        .all(|pair| pair.len() == 2 && pair[0] == "--index-root")
    {
        return Err(invalid());
    }
    // launch::parse also synthesizes a first tab from the scope. Only
    // the canonical roots are relevant to the resident handshake.
    let roots = crate::launch::parse(raw)?.roots;
    let session = surface::Session::connect(owner, &roots)?;
    let scoped = !roots.is_empty();
    let mut storage = crate::get_profile().join("Rust");
    if scoped {
        storage = storage.join("Scopes").join(crate::scope_key(&roots));
    }
    let _ = desktop_data::retire_clock(&storage);
    files::set_copy_storage(&storage);
    crate::shelf::set_storage(&storage);
    let lang = || {
        i18n::select(crate::preferences::saved_language(&storage).unwrap_or(i18n::FOLLOW_SYSTEM));
    };
    lang();
    let mut builder = EventLoopBuilder::<Signal>::with_user_event();
    let forward = Arc::new(std::sync::OnceLock::<Proxy>::new());
    let listener = forward.clone();
    builder.with_msg_hook(move |message| {
        let msg = unsafe { &*message.cast::<windows_sys::Win32::UI::WindowsAndMessaging::MSG>() };
        let command = match msg.message {
            crate::desktop_canvas::BLANK => {
                Signal::Background(msg.hwnd as isize, msg.wParam, msg.lParam)
            }
            windows_sys::Win32::UI::WindowsAndMessaging::WM_HOTKEY
                if msg.wParam == crate::widget_shortcut::ID as usize =>
            {
                Signal::Summon(msg.hwnd as isize, msg.lParam)
            }
            surface::TOGGLE => Signal::Toggle,
            surface::RELOAD => Signal::Reload,
            _ => return false,
        };
        if let Some(proxy) = listener.get() {
            let _ = proxy.send_event(command);
        }
        true
    });
    let event_loop = builder.build();
    let proxy = event_loop.create_proxy();
    let _ = forward.set(proxy.clone());
    let tx = queue(storage.clone(), roots.clone(), proxy.clone());
    native::run(event_loop, proxy, session, tx, roots, storage, scoped)
}

#[cfg(test)]
mod shelf_tests {
    use super::*;
    use crate::shelf;
    use std::fs;

    #[test]
    fn shelf_drop_is_copy_only_and_rejects_replaced_sources_before_handoff() {
        let _guard = shelf::fixture();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("report.txt");
        let destination = dir.path().join("out");
        fs::create_dir(&destination).unwrap();
        fs::write(&file, "before").unwrap();
        let view = shelf::request(&json!({"action":"add","paths":[file]})).unwrap();
        let ticket = json!({"revision":view["revision"],"ids":[view["items"][0]["id"]]});
        let paths = json!([view["items"][0]["path"]]);
        let mut request = json!({"shelf":ticket, "paths":paths, "path":destination});
        let drag = prepare_drag(&request).unwrap();
        assert!(fs::rename(&file, dir.path().join("old")).is_err());
        drop(drag);
        for mode in ["move", "auto"] {
            request["mode"] = mode.into();
            assert!(drop_files(&request).is_err());
        }
        request["cut"] = true.into();
        assert!(copy_files(&request).is_err());
        fs::rename(&file, dir.path().join("old")).unwrap();
        fs::write(&file, "after").unwrap();
        request["cut"] = false.into();
        request["mode"] = "copy".into();
        assert!(prepare_drag(&request).is_err());
        assert!(copy_files(&request).is_err());
        assert!(drop_files(&request).is_err());
        for kind in ["file", "locate", "properties", "text"] {
            assert!(invoke(&json!({"shelf":ticket, "kind":kind, "data":file}), &[]).is_err());
        }
        assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
        assert_eq!(fs::read(file).unwrap(), b"after");
        assert_eq!(fs::read(dir.path().join("old")).unwrap(), b"before");
    }
}
