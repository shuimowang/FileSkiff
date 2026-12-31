//! Opt-in GPUI timing and lifetime test. Run the test executable with
//! --ignored --exact native_picker::worker::tests::isolated_windows --nocapture
//! on a non-input Win32 desktop and a disposable user profile.
use super::{Round, Surface, appearance, build, placement, prepare, wire};
use gpui::{App, QuitMode, px, size};
use std::{cell::RefCell, rc::Rc, time::Instant};
use std::{path::PathBuf, time::Duration};

#[test]
#[ignore = "requires a separate non-input Windows desktop and a disposable profile"]
fn isolated_windows() {
    let root = PathBuf::from(std::env::var_os("FILESKIFF_RENDER_LAB").unwrap());
    assert_eq!(crate::get_profile(), root.join("Local/QingyuExplorer"));
    let folder = root.join("PickerSamples");
    assert!(folder.is_dir());
    let start = Instant::now();
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            cx.text_system().resolve_font(&appearance::interface_font());
            eprintln!("GPUI init {} us", start.elapsed().as_micros());
            cx.spawn(async move |cx| {
                let mut prior = None;
                for id in 1..=15 {
                    let t = Instant::now();
                    let option = ["--pick-folder", "--save-file", "--pick-file"][(id % 3) as usize];
                    let mut args = vec![
                        option.to_owned(),
                        format!("--initial-dir={}", folder.display()),
                        format!("--index-root={}", folder.display()),
                    ];
                    let app = if id % 2 == 0 {
                        "chrome.exe"
                    } else {
                        "msedge.exe"
                    };
                    let value = if option == "--save-file" {
                        args.push(format!("--name=Photo-{id}.png"));
                        args.push("--filter=*.png".into());
                        format!("Photo-{id}.png")
                    } else {
                        String::new()
                    };
                    let multiple = option == "--pick-file" && id % 2 == 0;
                    if multiple {
                        args.push("--multiple".into());
                    }
                    let req = wire::Request {
                        id,
                        app: app.into(),
                        origin: "0:none".into(),
                        args,
                        places: vec![],
                        directory_upload: option == "--pick-folder",
                    };
                    let (round, result) = Round::new(0, &req);
                    let session = cx.update(|app| prepare(&req, round.clone(), app)).unwrap();
                    assert_eq!(session.recipient.as_deref(), Some(app));
                    assert_eq!(session.config["name"], value);
                    assert_eq!(session.config["multiple"], multiple);
                    let setup = t.elapsed().as_micros();
                    let (display, bounds) =
                        cx.update(|app| placement::standalone(app, size(px(956.), px(618.))));
                    let surface=if id%2==1 {
                        let reserved=Surface::reserve(1,display,bounds,cx).await.unwrap();
                        assert!(reserved.slot.read_with(cx,|s,_|s.0.is_none()));
                        assert!(reserved.handle.update(cx, |_,w,_|{
                            let hwnd=placement::hwnd(w).unwrap();
                            unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(hwnd as _) == 0 }
                        }).unwrap());
                        Some(reserved)
                    } else {None};
                    let mount = Instant::now();
                    let reserved=surface.is_some();
                    let view = Rc::new(RefCell::new(None));
                    let reference = view.clone();
                    let (handle, presented) =
                        build(session, round.clone(), display, bounds, surface, cx, move |e| {
                            *reference.borrow_mut() = Some(e.downgrade());
                        })
                        .await
                        .unwrap();
                    let created = t.elapsed().as_micros();
                    let bind=mount.elapsed().as_micros();
                    let browser = view.take().unwrap();
                    presented.set(true);
                    let hwnd = handle
                        .update(cx, |_, w, _| placement::hwnd(w).unwrap())
                        .unwrap();
                    assert_ne!(prior, Some(hwnd));
                    prior = Some(hwnd);
                    for _ in 0..200 {
                        if browser.update(cx, |s, _| !s.busy && !s.reading).unwrap() {
                            break;
                        }
                        cx.background_executor()
                            .timer(Duration::from_millis(10))
                            .await;
                    }
                    let ready = t.elapsed().as_micros();
                    browser
                        .update(cx, |s, cx| {
                            assert!(!s.busy && !s.reading);
                            assert!(s.batch.len() == 0 && s.selected.is_empty());
                            assert_eq!(s.name.read(cx).value().as_ref(), value);
                            assert!(s.filter.read(cx).value().is_empty());
                            assert!(!s.rows.is_empty());
                        })
                        .unwrap();
                    unsafe {
                        use windows_sys::Win32::UI::WindowsAndMessaging::*;
                        assert_eq!(IsWindowVisible(hwnd as _), 0);
                        assert_ne!(PostMessageW(hwnd as _, WM_CLOSE, 0, 0), 0);
                    }
                    let reply = result.recv().await.unwrap();
                    assert_eq!((reply.id, reply.code), (id, 1));
                    handle.update(cx, |_, w, _| w.remove_window()).unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(110))
                        .await;
                    assert!(browser.upgrade().is_none(), "stale picker view retained");
                    assert!(cx.update(|app| app.windows().is_empty()));
                    eprintln!("renderer {id} {option} setup={setup} draw={created} list={ready} reserved={reserved} mount={bind}");
                }
                eprintln!("15 independent windows completed");
                cx.update(|app| app.quit());
            })
            .detach();
        });
}
