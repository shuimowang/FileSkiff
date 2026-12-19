//! The resident owns a single desktop surface. Only mapped windows and menus
//! occupy the WebView region. Icons are alpha-composited on the native layer.
mod empty;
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
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget},
    platform::windows::{EventLoopBuilderExtWindows, WindowBuilderExtWindows, WindowExtWindows},
    window::{Window, WindowBuilder},
};
use wry::{DragDropEvent, NewWindowResponse, WebContext, WebView, WebViewBuilder};

type Result<T> = std::result::Result<T, String>;
type Proxy = EventLoopProxy<Signal>;

enum Signal {
    Request(Value),
    BinProgress(files::bin::Progress),
    Reply(Value),
    Toggle,
    Background(usize, isize),
    Reload,
    Dirty,
    Drop(Value),
    Drag(files::drag::Prepared),
}
struct View {
    web: WebView,
    window: Window,
    ready: bool,
}
impl View {
    fn send(&self, name: &str, data: Value) {
        let _ = self
            .web
            .evaluate_script(&format!("window.desktopEvent?.({name:?},{data})"));
    }
}

fn invalid() -> String {
    t("请求格式无效。", "Invalid request.").into()
}

fn create_view(
    event_loop: &EventLoopWindowTarget<Signal>,
    proxy: Proxy,
    context: &mut WebContext,
    scoped: bool,
) -> Result<(View, Option<desktop_host::Host>)> {
    let builder = WindowBuilder::new()
        .with_title(t("青屿桌面", "FileSkiff desktop"))
        .with_visible(false)
        .with_focused(false)
        .with_drag_and_drop(false)
        .with_inner_size(LogicalSize::new(1120., 710.));
    let builder = if scoped {
        builder
    } else {
        // Keep Tao's normal WM_NCCALCSIZE path for the desktop child.
        // The native host removes the actual frame before the first show.
        // Tao's borderless path reserves resize insets even for a child.
        builder
            .with_decorations(true)
            .with_skip_taskbar(true)
            .with_maximizable(false)
            .with_minimizable(false)
            .with_resizable(false)
            .with_parent_window(desktop_host::parent()?)
    };
    let window = builder.build(event_loop).map_err(|e| e.to_string())?;
    let host = if !scoped {
        Some(desktop_host::Host::attach(window.hwnd())?)
    } else {
        None
    };
    let page=format!(r#"<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><style>{}</style></head><body class="surface"><script>{}</script><script>{}</script><script>{}</script><script>{}</script></body></html>"#,
        include_str!("../ui/desktop.css"),include_str!("../ui/i18n.js"),include_str!("../ui/desktop_icons.js"),include_str!("../ui/desktop_glass.js"),include_str!("../ui/desktop.js")).into_bytes();
    let drops = proxy.clone();
    let web=WebViewBuilder::new_with_web_context(context)
        .with_focused(false).with_devtools(false)
        .with_navigation_handler(|url|matches!(url.as_str(),"http://skiffdesk.ui/index.html"|"skiffdesk://ui/index.html"))
        .with_new_window_req_handler(|_,_|NewWindowResponse::Deny)
        .with_asynchronous_custom_protocol("skiffdesk".into(),move|_,request,responder|{
            let path=request.uri().path();
            let index=path=="/index.html";
            responder.respond(wry::http::Response::builder().status(if index{200}else{404})
                .header("Content-Type","text/html; charset=utf-8")
                .header("Content-Security-Policy","default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self' data:; base-uri 'none'; form-action 'none'")
                .body(if index{page.clone()}else{vec![]}).unwrap());
        })
        .with_url("skiffdesk://ui/index.html")
        .with_ipc_handler(move|msg|{
            if !matches!(msg.uri().host(),Some("ui"|"skiffdesk.ui"))||msg.body().len()>24<<20{return}
            if let Ok(req)=serde_json::from_str::<Value>(msg.body()){
                let _=proxy.send_event(Signal::Request(req));
            }
        })
        .with_drag_drop_handler(move |event|{
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
            if files::drag::active(){return true;}
            let (phase,position,items)=match event{
                DragDropEvent::Enter{position,..}|DragDropEvent::Over{position}=>("over",position,vec![]),
                DragDropEvent::Drop{paths,position} if (1..=500).contains(&paths.len())=>{
                    let items=paths.iter().map(|p|json!({"path":crate::clean_path(p)})).collect();
                    ("drop",position,items)
                }
                _=>("leave",(0,0),vec![])
            };
            let ctrl=unsafe {GetKeyState(VK_CONTROL as i32)}<0;
            let shift=unsafe {GetKeyState(VK_SHIFT as i32)}<0;
            let _=drops.send_event(Signal::Drop(json!({"phase":phase,"x":position.0,"y":position.1,"items":items,"ctrlKey":ctrl,"shiftKey":shift})));
            true
        })
        .build(&window).map_err(|e|e.to_string())?;
    Ok((
        View {
            web,
            window,
            ready: false,
        },
        host,
    ))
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
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                && let Some(folder) = previews::linked_directory(path)
            {
                start_folder(&folder, false, roots)?;
            } else {
                files::open(data)?;
            }
        }
        "properties" => files::show_properties(data)?,
        _ => return Err(invalid()),
    };
    Ok(Value::Null)
}

struct Watches {
    watcher: Option<RecommendedWatcher>,
    paths: HashSet<PathBuf>,
}
impl Watches {
    fn new(storage: &Path, proxy: Proxy) -> Self {
        let root = storage.to_owned();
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
                let _ = proxy.send_event(Signal::Dirty);
            })
            .ok();
        if let Some(w) = &mut watcher {
            let _ = w.watch(storage, RecursiveMode::NonRecursive);
        }
        Self {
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
        for path in next.difference(&self.paths) {
            let _ = w.watch(path, RecursiveMode::NonRecursive);
        }
        self.paths = next;
    }
}

fn queue(root: PathBuf, roots: Vec<String>, proxy: Proxy) -> mpsc::SyncSender<Value> {
    let (tx, rx) = mpsc::sync_channel::<Value>(48);
    thread::spawn(move || {
        let mut watch = Watches::new(&root, proxy.clone());
        let recycle = Arc::new(empty::EmptyBin::default());
        for args in rx {
            let id = args["id_"].as_u64().unwrap_or(0);
            let reply = |data| Signal::Reply(crate::response(id, data));
            let cmd = args["op"].as_str().unwrap_or_default().to_owned();
            let event = match cmd.as_str() {
                "data" => {
                    let result = desktop_data::request(&root, &args);
                    if let Ok(value) = &result
                        && value["groups"].is_array()
                    {
                        watch.update(value);
                    }
                    reply(result)
                }
                "run" | "icons" | "copy" | "drag" | "folder" | "transfer" | "rename"
                | "newFolder" | "paste" | "recycle" | "binStatus" | "openBin" | "preview"
                | "binPrepare" | "binCommit" | "binDiscard" => {
                    let recycle = Arc::clone(&recycle);
                    let proxy = proxy.clone();
                    let roots = roots.clone();
                    let _ = thread::Builder::new()
                        .name("fileskiff-desktop-item".into())
                        .spawn(move || {
                            let response = match cmd.as_str() {
                                "run" => invoke(&args, &roots),
                                "transfer" => drop_files(&args),
                                "openBin" => {
                                    crate::automation::open_recycle_bin_from_desktop(&roots)
                                        .map(|_| Value::Null)
                                }
                                "binStatus" => bin_status(),
                                "binPrepare" | "binCommit" | "binDiscard" => {
                                    // Scoped previews should never clear the real system bin.
                                    if !roots.is_empty() {
                                        Err(invalid())
                                    } else {
                                        recycle.request(&args, &proxy)
                                    }
                                }
                                "preview" => crate::desktop_look::open(&args, &roots),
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
                                "copy" => crate::strings(&args, "paths")
                                    .and_then(|paths| {
                                        files::copy_file_paths(&paths, args["cut"] == true)
                                    })
                                    .map(|_| Value::Null),
                                "folder" => files::choose_folder(
                                    args["owner"].as_i64().unwrap_or(0) as isize,
                                    "",
                                )
                                .map(|v| json!(v)),
                                _ => {
                                    match crate::strings(&args, "paths")
                                        .and_then(|paths| files::drag::desktop(&paths))
                                    {
                                        Ok(drag) => {
                                            let _ = proxy.send_event(Signal::Drag(drag));
                                            Ok(Value::Null)
                                        }
                                        Err(e) => Err(e),
                                    }
                                }
                            };
                            let _ = proxy.send_event(Signal::Reply(crate::response(id, response)));
                        });
                    continue;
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
    files::set_copy_storage(&storage);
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
            crate::desktop_canvas::BLANK => Signal::Background(msg.wParam, msg.lParam),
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
    let mut context = WebContext::new(Some(storage.join("WebView")));
    let (mut desktop, host) = create_view(&event_loop, proxy.clone(), &mut context, scoped)?;
    let canvas = if host.is_some() {
        let drop_proxy = proxy.clone();
        Some(crate::desktop_canvas::Canvas::attach(
            desktop.window.hwnd(),
            move |data| {
                if !files::drag::active() {
                    let _ = drop_proxy.send_event(Signal::Drop(data));
                }
            },
        )?)
    } else {
        None
    };
    let mut geometry = if let Some(shell) = &host {
        shell.refresh()?
    } else {
        Value::Null
    };
    let tx = queue(storage.clone(), roots.clone(), proxy.clone());
    let mut _warmup = None;
    let mut next_check = Instant::now() + Duration::from_secs(1);
    let mut refresh = None;
    let started = Instant::now();
    event_loop.run(move |event, _, flow| {
        let shutdown = || {
            if let Some(layer) = &canvas {
                layer.hide();
            }
            if let Some(shell) = &host {
                shell.restore();
            }
        };
        if matches!(&event, Event::LoopDestroyed) {
            shutdown();
            return;
        }
        let now = Instant::now();
        if now >= next_check {
            next_check = now + Duration::from_secs(1);
            if !session.alive() || (!desktop.ready && started.elapsed() > Duration::from_secs(18)) {
                shutdown();
                *flow = ControlFlow::Exit;
                return;
            }
            if let Some(shell) = &host {
                if canvas
                    .as_ref()
                    .is_some_and(|c| c.fit(desktop.ready).is_err())
                {
                    shutdown();
                    *flow = ControlFlow::Exit;
                    return;
                }
                match shell.refresh() {
                    Ok(g) if g != geometry => {
                        geometry = g;
                        desktop.send("screens", geometry.clone());
                    }
                    Err(_) => {
                        shutdown();
                        *flow = ControlFlow::Exit;
                        return;
                    }
                    _ => (),
                }
            }
        }
        if refresh.is_some_and(|at| now >= at) {
            refresh = None;
            desktop.send("changed", Value::Null);
        }
        *flow = ControlFlow::WaitUntil(refresh.unwrap_or(next_check).min(next_check));
        match event {
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested | WindowEvent::Destroyed,
                ..
            } => {
                if window_id == desktop.window.id() {
                    shutdown();
                    *flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(signal) => match signal {
                Signal::Background(message, point) => {
                    let msg = message & 0xffff;
                    if msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_RBUTTONUP as usize {
                        let _ = desktop.web.focus();
                    }
                    desktop.send(
                        "input",
                        json!({"msg":msg, "flags":(message >> 16)&0xffff,"delta":((message as u64)>>32) as i16,
                            "x":point as i16, "y":(point >> 16) as i16, "key":point as u32}),
                    );
                }
                Signal::Toggle => desktop.send("toggle", Value::Null),
                Signal::Reload => {
                    i18n::select(
                        crate::preferences::saved_language(&storage).unwrap_or(i18n::FOLLOW_SYSTEM),
                    );
                    desktop.send("language", i18n::ui());
                }
                Signal::Dirty => {
                    let deadline = *refresh.get_or_insert(now + Duration::from_millis(180));
                    *flow = ControlFlow::WaitUntil(next_check.min(deadline));
                }
                Signal::Reply(msg) => desktop.send("reply", msg),
                Signal::BinProgress(update)=>desktop.send("binProgress",json!(update)),
                Signal::Drop(data) => desktop.send("drop", data),
                Signal::Drag(drag) => {
                    if let Err(e) = drag.start(desktop.window.hwnd() as _) {
                        desktop.send("error", e.into());
                    }
                }
                Signal::Request(mut args) => {
                    let Some(id) = args["id_"].as_u64() else {
                        return;
                    };
                    let command = args["op"].as_str().unwrap_or_default().to_owned();
                    let response = match command.as_str() {
                        "boot" => Ok(
                            json!({"language":i18n::ui(),"environment":geometry,"scoped":scoped}),
                        ),
                        "focus" => {
                            let _=desktop.web.focus();
                            Ok(Value::Null)
                        }
                        "clip" => {
                            if let Some(layer) = &canvas
                                && layer.region(&args["rects"]).is_err()
                            {
                                shutdown();
                                *flow = ControlFlow::Exit;
                            }
                            return;
                        }
                        "paint" => {
                            if let Some(layer) = &canvas
                                && let Err(e) = layer.paint(&args)
                            {
                                desktop.send("paintError", e.into());
                            }
                            return;
                        }
                        "ready" => {
                            if !desktop.ready {
                                if let Some(shell) = &host {
                                    if !session.alive()
                                        || shell.show().is_err()
                                        || canvas.as_ref().is_none_or(|c| c.fit(true).is_err())
                                    {
                                        shutdown();
                                        *flow = ControlFlow::Exit;
                                        return;
                                    }
                                } else {
                                    desktop.window.set_visible(true);
                                }
                                if session.ready(desktop.window.hwnd()).is_err() {
                                    shutdown();
                                    *flow = ControlFlow::Exit;
                                    return;
                                }
                                desktop.ready = true;
                                _warmup = crate::automation::prime::supervise(roots.clone());
                            }
                            return;
                        }
                        "stop" => session.stop().map(|_| Value::Null),
                        "autoDrag" => {
                            use windows_sys::Win32::{
                                Foundation::POINT, UI::WindowsAndMessaging::*,
                            };
                            let mut pos = POINT::default();
                            let h = desktop.window.hwnd() as _;
                            let outside = unsafe {
                                GetCursorPos(&mut pos) != 0
                                    && GetAncestor(WindowFromPoint(pos), GA_ROOT)
                                        != GetAncestor(h, GA_ROOT)
                            };
                            Ok(outside.into())
                        }
                        _ => {
                            if command == "folder" || command == "binCommit" {
                                args["owner"] = json!(desktop.window.hwnd());
                            }
                            if tx.try_send(args).is_ok() {
                                return;
                            }
                            Err(t(
                                "文件操作较多，请稍后重试。",
                                "Too many file operations. Try again shortly.",
                            )
                            .into())
                        }
                    };
                    desktop.send("reply", crate::response(id, response));
                }
            },
            _ => {}
        }
    });
}
