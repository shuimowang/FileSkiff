//! A short-lived GPUI application, never a persistent picker window.
//! Direct CLI pickers keep their process/status/EOF contract.
use super::*;
use crate::picker::{wire, worker::Round};
use std::io;

fn prepare(req: &wire::Request, round: Arc<Round>, cx: &mut App) -> Option<Session> {
    let picker = picker::parse_request(&req.args, Some(round), &req.places).ok()??;
    let args = picker.launch();
    if args.tabs.len() != 1 {
        return None;
    }
    let mut storage = crate::get_profile().join("Rust");
    if !args.roots.is_empty() {
        storage = storage.join("Scopes").join(crate::scope_key(&args.roots));
    }
    std::fs::create_dir_all(&storage).ok()?;
    crate::shelf::set_storage(&storage);
    let prefs = Preferences::new(storage.clone(), true);
    let theme = prefs.initial_theme();
    let (old, _) = prefs.load();
    let prefs = &old["prefs"];
    crate::i18n::select(
        prefs["language"]
            .as_str()
            .unwrap_or(crate::i18n::FOLLOW_SYSTEM),
    );
    let config = picker.config();
    let mode = match config["mode"].as_str()? {
        "file" => Mode::File,
        "folder" => Mode::Folder,
        "save" => Mode::Save,
        _ => return None,
    };
    let dark = matches!(theme, Some(tao::window::Theme::Dark))
        || (theme.is_none()
            && matches!(
                cx.window_appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ));
    let options = settings::Options::read(prefs);
    keys::install(options.shortcuts.clone(), cx);
    appearance::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let first = args.tabs.into_iter().next()?;
    Some(Session {
        mode,
        recipient: Some(placement::recipient(config["dialogApp"].as_str())),
        picker: Some(picker),
        config,
        storage,
        roots: args.roots,
        path: first.folder,
        reveal: first.selection,
        preview: false,
        show_hidden: prefs["showHidden"] == true,
        options,
        dark,
        maximized: false,
    })
}

// Overlap one cancellable local listing with the Win32 window and
// swap-chain creation. Never wait on disk before showing the frame.
pub(super) struct ReadAhead {
    pub owner: Arc<()>,
    pub rows: async_channel::Receiver<Result<data::Listing, String>>,
}
impl ReadAhead {
    fn start(session: &Session, cx: &AsyncApp) -> Option<Self> {
        if session.config["source"] != "default" {
            return None;
        }
        let picker = session.picker.clone()?;
        let path = session.path.clone();
        let hidden = session.show_hidden;
        let protected = hidden && session.options.protected;
        let owner = Arc::new(());
        let ticket = Arc::downgrade(&owner);
        let (tx, rows) = async_channel::bounded(1);
        cx.background_executor()
            .spawn(async move {
                let result = data::list_files(&path, Some(&picker), hidden, protected, &[], || {
                    ticket.strong_count() == 0
                });
                let _ = tx.try_send(result);
            })
            .detach();
        Some(Self { owner, rows })
    }
}

fn window_options(
    display: Option<DisplayId>,
    bounds: Bounds<Pixels>,
    title: &str,
) -> WindowOptions {
    WindowOptions {
        display_id: display,
        show: false,
        focus: false,
        is_minimizable: false,
        is_resizable: false,
        is_movable: false,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(700.), px(440.))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_owned().into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

// A fresh, never-shown surface. There is no session, directory, browser
// selection or way to submit until the resident sends a validated request.
struct Slot(Option<Entity<Browser>>);
impl Render for Slot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.0 {
            Some(view) => view.clone().into_any_element(),
            None => div().into_any_element(),
        }
    }
}

struct Surface {
    owner: isize,
    display: Option<DisplayId>,
    bounds: Bounds<Pixels>,
    handle: WindowHandle<Root>,
    slot: Entity<Slot>,
}

impl Surface {
    async fn reserve(
        owner: isize,
        display: Option<DisplayId>,
        bounds: Bounds<Pixels>,
        cx: &mut AsyncApp,
    ) -> Option<Self> {
        let slot = cx.new(|_| Slot(None));
        let view = slot.clone();
        let handle = cx
            .open_window(
                window_options(display, bounds, "FileSkiff"),
                move |w, cx| cx.new(|cx| Root::new(view, w, cx)),
            )
            .await
            .ok()?;
        Some(Self {
            owner,
            display,
            bounds,
            handle,
            slot,
        })
    }
    fn discard(self, cx: &mut AsyncApp) {
        let _ = self.handle.update(cx, |_, w, _| w.remove_window());
    }
    fn fits(&self, host: &placement::Target) -> bool {
        host.owned_by(self.owner)
            && self.display == Some(host.display)
            && self.bounds == host.bounds()
    }
}

async fn build(
    session: Session,
    round: Arc<Round>,
    display: Option<DisplayId>,
    bounds: Bounds<Pixels>,
    surface: Option<Surface>,
    cx: &mut AsyncApp,
    mounted: impl FnOnce(&Entity<Browser>) + 'static,
) -> Option<(WindowHandle<Root>, std::rc::Rc<std::cell::Cell<bool>>)> {
    let title = format!(
        "{}  ·  {}  ·  FileSkiff",
        session.mode.title(),
        session.recipient.as_deref()?
    );
    let presented = std::rc::Rc::new(std::cell::Cell::new(false));
    let visible = presented.clone();
    let first = ReadAhead::start(&session, cx);
    let mount = move |w: &mut Window, cx: &mut App| {
        let picker = session.picker.clone().expect("verified dialog");
        w.on_window_should_close(cx, move |_, _| {
            if visible.get() {
                picker.close_request()
            } else {
                round.fallback()
            }
            false
        });
        let view = cx.new(|cx| Browser::new_with_listing(session, InitialRead::Now, first, w, cx));
        mounted(&view);
        view
    };
    let handle = if let Some(surface) = surface {
        let handle = surface.handle;
        // Do not show an empty frame. Draw the real root synchronously, as
        // App::open_window does for a normal unprepared GPUI window.
        cx.update_window(handle.into(), move |_, w, cx| {
            w.set_window_title(&title);
            let view = mount(w, cx);
            surface.slot.update(cx, |slot, cx| {
                slot.0 = Some(view);
                cx.notify();
            });
            w.refresh();
            w.draw(cx).clear(cx);
        })
        .ok()?;
        handle
    } else {
        cx.open_window(window_options(display, bounds, &title), move |w, cx| {
            let view = mount(w, cx);
            cx.new(|cx| Root::new(view, w, cx))
        })
        .await
        .ok()?
    };
    Some((handle, presented))
}
async fn open(
    req: &wire::Request,
    surface: &mut Option<Surface>,
    round: Arc<Round>,
    cx: &mut AsyncApp,
) -> Option<WindowHandle<Root>> {
    let session = cx.update(|app| prepare(req, round.clone(), app))?;
    let host = placement::Target::for_worker(&round.pairing)?;
    let ready = match surface.take() {
        Some(s) if s.fits(&host) => Some(s),
        Some(s) => {
            s.discard(cx);
            None
        }
        None => None,
    };
    let (handle, presented) = build(
        session,
        round.clone(),
        Some(host.display),
        host.bounds(),
        ready,
        cx,
        |_| {},
    )
    .await?;
    let child = handle
        .update(cx, |_, w, _| placement::hwnd(w))
        .ok()
        .flatten();
    // An unresponsive Shell control must not block the GPUI thread.
    // Keep dispatching resize, paint and close messages until the *full*
    // native snapshot matches. No session is presented on a stale result.
    let shown = if let Some(child) = child.filter(|&h| host.position(h)) {
        let check = round.clone();
        let verified = cx
            .background_executor()
            .spawn(async move { check.pairing.verify_worker().then(std::time::Instant::now) })
            .await;
        verified.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(160))
            && !round.busy()
            && round.pairing.preparing()
            && host.reveal(child, &round.pairing)
    } else {
        false
    };
    if !shown {
        let _ = handle.update(cx, |_, w, _| w.remove_window());
        return None;
    }
    presented.set(true);
    Some(handle)
}

async fn serve_one(
    req: wire::Request,
    resident: u32,
    mut surface: Option<Surface>,
    cx: &mut AsyncApp,
) -> Option<wire::Reply> {
    let (round, responded) = Round::new(resident, &req);
    let window = open(&req, &mut surface, round.clone(), cx).await;
    if let Some(unused) = surface {
        unused.discard(cx);
    }
    let closing = round.clone();
    // Only one window is ever allowed here; an unexpected teardown
    // hands the unchanged native dialog back, never presses its OK button.
    let _closed = cx.update(|app| app.on_window_closed(move |_, _| closing.fallback()));
    if window.is_none() {
        round.fallback();
    }
    let mut reply = responded.recv().await.ok()?;
    if let Some(handle) = window {
        round.handoff(&mut reply, cx).await;
        handle.update(cx, |_, w, _| w.remove_window()).ok()?;
    }
    Some(reply)
}

pub(crate) fn serve() -> Result<(), String> {
    let inbox = picker::worker::connect().map_err(|e| e.to_string())?;
    let _guard = crate::uninstall::Guard::desktop()?;
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            // Bring up DirectWrite and the shared graphics device without opening
            // an HWND, enumerating a directory, or holding a file selection.
            let _ = cx.text_system().resolve_font(&appearance::interface_font());
            cx.spawn(async move |cx| {
                let mut reserved: Option<Surface> = None;
                while let Ok(command) = inbox.requests.recv().await {
                    let req = match command {
                        wire::Command::Prepare { owner } => {
                            if let Some(unused) = reserved.take() {
                                unused.discard(cx);
                            }
                            if let Some(place) = placement::Target::for_owner(owner) {
                                reserved = Surface::reserve(
                                    owner,
                                    Some(place.display),
                                    place.bounds(),
                                    cx,
                                )
                                .await;
                            }
                            continue;
                        }
                        wire::Command::Show(req) => req,
                    };
                    let Some(reply) = serve_one(req, inbox.resident, reserved.take(), cx).await
                    else {
                        break;
                    };
                    if wire::send(io::stdout().lock(), &reply).is_err() {
                        break;
                    }
                }
                cx.update(|app| app.quit());
            })
            .detach();
        });
    Ok(())
}

#[cfg(test)]
mod tests;
