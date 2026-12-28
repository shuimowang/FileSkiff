//! Separate native desktop Quick Look. The requesting desktop retains its
//! selection and only lends a read-only list of paths over the private pipe.
use super::{
    inspector::Inspector,
    view::{Palette, icon_button},
    *,
};

struct Peek {
    content: Entity<Inspector>,
    focus: FocusHandle,
    rows: Vec<Row>,
    // Distinct from the reader's cursor, which may have advanced with arrows.
    requested: String,
    pos: usize,
    dark: bool,
    copied: bool,
}
fn invalid() -> String {
    t("请求格式无效。", "Invalid request.").into()
}

fn snapshot(request: &Value, roots: &[String]) -> Result<(Vec<Row>, usize), String> {
    let items = request["items"].as_array().ok_or_else(invalid)?;
    let pos = request["index"].as_u64().ok_or_else(invalid)? as usize;
    if pos >= items.len() || items.len() > 512 {
        return Err(invalid());
    }
    // Do not stat the whole directory while opening a single item. Preview
    // workers already own metadata reads and cancel stale decode requests.
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let path = item["path"]
            .as_str()
            .filter(|p| data::in_scope(p, roots))
            .ok_or_else(invalid)?;
        let dir = item["isDir"].as_bool().ok_or_else(invalid)?;
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path)
            .to_owned();
        rows.push(Row {
            name,
            path: path.to_owned(),
            dir,
            bytes: item["size"].as_u64().unwrap_or(0),
            size_known: item["size"].is_u64(),
            modified: data::ModifiedTime::from_ms(item["modified"].as_i64()),
            shelf: None,
        });
    }
    Ok((rows, pos))
}

pub(crate) fn run(args: Vec<String>) -> Result<(), String> {
    if args
        .chunks(2)
        .any(|s| s.len() != 2 || s[0] != "--index-root")
    {
        return Err(invalid());
    }
    let _guard = crate::uninstall::Guard::desktop()?;
    crate::picker::prevent_inheritance();
    let request = crate::desktop_look::read()?;
    let source: crate::desktop_look::Source =
        serde_json::from_value(request["source"].clone()).map_err(|_| invalid())?;
    let roots = launch::parse(args)?.roots;
    let mut storage = crate::get_profile().join("Rust");
    let mut allowed = roots.clone();
    if !roots.is_empty() {
        storage = storage.join("Scopes").join(crate::scope_key(&roots));
        for dir in ["Desktop", "PublicDesktop"] {
            allowed.push(storage.join(dir).to_string_lossy().into_owned());
        }
    }
    let (prefs, _) = Preferences::new(storage, true).load();
    crate::i18n::select(
        prefs["prefs"]["language"]
            .as_str()
            .unwrap_or(crate::i18n::FOLLOW_SYSTEM),
    );
    let options = settings::Options::read(&prefs["prefs"]);
    let shortcuts = keys::Keymap::read(&prefs["prefs"]["shortcuts"]);
    let (rows, pos) = snapshot(&request, &allowed)?;
    let updates = (request["source"]["surface"].as_i64().unwrap_or_default() != 0)
        .then(crate::desktop_look::updates)
        .transpose()?;
    let failed = std::rc::Rc::new(std::cell::Cell::new(true));
    let outcome = failed.clone();
    gpui_platform::application().run(move |cx| {
        gpui_component::init(cx);
        keys::install(shortcuts, cx);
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
        let opts = WindowOptions {
            // Have Windows place the preview without unconditionally taking
            // focus. The original request is checked again at first frame.
            focus: false,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(960.), px(640.)),
                cx,
            ))),
            window_min_size: Some(size(px(500.), px(340.))),
            titlebar: Some(TitlebarOptions {
                title: Some(t("文件预览", "File preview").into()),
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
            let peek = cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(w, cx);
                if let Some(updates) = updates {
                    cx.spawn_in(w, async move |this: WeakEntity<Peek>, cx| {
                        while let Ok(request) = updates.recv().await {
                            let Ok((rows, pos)) = snapshot(&request, &allowed) else {
                                continue;
                            };
                            if this
                                .update_in(cx, |s, w, cx| s.follow(rows, pos, w, cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                    .detach();
                }
                let navigation_roots = roots.clone();
                let content = cx.new(|cx| {
                    let mut v = Inspector::new_full(dark, roots, cx);
                    v.begin_full(rows[pos].clone(), None, options.autoplay, cx);
                    v
                });
                cx.subscribe(
                    &content,
                    move |_: &mut Peek, source, event: &inspector::LinkLocation, cx| {
                        let path = event.target.as_deref().unwrap_or(&event.folder);
                        if let Err(reason) =
                            spawn_target(path, &navigation_roots, true, event.target.is_some())
                        {
                            source.update(cx, |i, cx| i.show_link_error(reason, cx));
                        }
                    },
                )
                .detach();
                if options.follows_system() {
                    cx.observe_window_appearance(w, move |s: &mut Peek, w, cx| {
                        let dark = options.dark(cx);
                        if dark != s.dark {
                            s.dark = dark;
                            crate::native_picker::appearance::change(
                                if dark {
                                    ThemeMode::Dark
                                } else {
                                    ThemeMode::Light
                                },
                                Some(w),
                                cx,
                            );
                            s.content.update(cx, |i, cx| i.set_dark(dark, cx));
                            cx.notify();
                        }
                    })
                    .detach();
                }
                Peek {
                    content,
                    focus,
                    requested: rows[pos].path.clone(),
                    rows,
                    pos,
                    dark,
                    copied: false,
                }
            });
            let weak = peek.downgrade();
            w.on_window_should_close(cx, move |_, cx| {
                weak.update(cx, |s, cx| s.release(cx)).unwrap_or(true)
            });
            cx.new(|cx| Root::new(peek, w, cx))
        });
        cx.spawn(async move |cx| match open.await {
            Ok(handle) => {
                if let Ok(Some(h)) = handle.update(cx, |_, w, _| placement::hwnd(w)) {
                    outcome.set(false);
                    crate::desktop_look::ready(h, source);
                } else {
                    cx.update(|cx| cx.quit());
                }
            }
            Err(e) => {
                eprintln!("{e}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    if failed.get() {
        return Err(t("无法打开预览。", "Could not open the preview.").into());
    }
    Ok(())
}

impl Peek {
    fn follow(&mut self, rows: Vec<Row>, pos: usize, w: &mut Window, cx: &mut Context<Self>) {
        let target = &rows[pos];
        if target.path == self.requested {
            return;
        }
        let changing = target.path != self.rows[self.pos].path;
        if changing && self.content.update(cx, |i, cx| i.block_close(cx)) {
            return;
        }
        self.requested.clone_from(&target.path);
        self.pos = pos;
        self.rows = rows;
        if changing {
            self.copied = false;
            self.focus.focus(w, cx);
            self.content
                .update(cx, |i, cx| i.show(Some(self.rows[pos].clone()), 1, cx));
        }
        cx.notify();
    }
    fn release(&mut self, cx: &mut Context<Self>) -> bool {
        self.content.update(cx, |s, cx| {
            if s.block_close(cx) {
                return false;
            }
            s.show(None, 0, cx);
            true
        })
    }
    fn jump(&mut self, pos: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.pos == pos
            || pos >= self.rows.len()
            || self.content.update(cx, |i, cx| i.block_close(cx))
        {
            return;
        }
        self.pos = pos;
        self.copied = false;
        self.focus.focus(w, cx);
        self.content
            .update(cx, |i, cx| i.show(Some(self.rows[pos].clone()), 1, cx));
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(event) = self.content.read(cx).preview_event(e, w, cx) else {
            return;
        };
        let e = event.as_ref();
        // While editing the inspector's search field, leave propagation to
        // the field. First Esc closes Find, second Esc closes the window.
        if self.content.update(cx, |i, cx| i.full_key(e, w, cx)) {
            return;
        }
        let m = e.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift {
            return;
        }
        match e.keystroke.key.as_str() {
            "escape" | "space" if !e.is_held => {
                if self.release(cx) {
                    w.remove_window();
                }
            }
            "left" | "up" => self.jump(self.pos.saturating_sub(1), w, cx),
            "right" | "down" => self.jump(self.pos + 1, w, cx),
            "home" => self.jump(0, w, cx),
            "end" => self.jump(self.rows.len() - 1, w, cx),
            "f11" if !e.is_held => w.toggle_fullscreen(),
            _ => return,
        }
        cx.stop_propagation();
    }
}
fn tool(
    id: &'static str,
    symbol: &'static str,
    label: &'static str,
    key: &'static str,
    p: Palette,
) -> Stateful<Div> {
    let scope = if id == "close" {
        keys::Scope::Main
    } else {
        keys::Scope::Preview
    };
    icon_button(id, symbol, p).tooltip(view::hint_in(scope, label, key))
}
impl Render for Peek {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let row = &self.rows[self.pos];
        let head = div()
            .flex()
            .items_center()
            .h(px(48.))
            .flex_none()
            .px_3()
            .gap_2()
            .border_b_1()
            .border_color(p.edge)
            .child(
                tool("prev", "\u{e76b}", t("上一项", "Previous item"), "← / ↑", p)
                    .when(self.pos == 0, |d| d.opacity(0.35))
                    .on_click(cx.listener(|s, _, w, cx| s.jump(s.pos.saturating_sub(1), w, cx))),
            )
            .child(div().text_color(p.dim).text_size(px(13.)).child(format!(
                "{} / {}",
                self.pos + 1,
                self.rows.len()
            )))
            .child(
                tool("next", "\u{e76c}", t("下一项", "Next item"), "→ / ↓", p)
                    .when(self.pos + 1 == self.rows.len(), |d| d.opacity(0.35))
                    .on_click(cx.listener(|s, _, w, cx| s.jump(s.pos + 1, w, cx))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(row.name.clone()),
            )
            .child(
                tool(
                    "copy",
                    if self.copied { "\u{e73e}" } else { "\u{e71b}" },
                    t("复制路径", "Copy path"),
                    "",
                    p,
                )
                .on_click(cx.listener(|s, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(s.rows[s.pos].path.clone()));
                    s.copied = true;
                    cx.notify();
                })),
            )
            .child(
                tool(
                    "fullscreen",
                    if w.is_fullscreen() {
                        "\u{e73f}"
                    } else {
                        "\u{e740}"
                    },
                    t("切换全屏预览", "Toggle full view"),
                    "F11",
                    p,
                )
                .on_click(cx.listener(|_, _, w, _| w.toggle_fullscreen())),
            )
            .child(
                tool(
                    "close",
                    "\u{e711}",
                    t("关闭预览", "Close preview"),
                    "Esc / Space",
                    p,
                )
                .on_click(cx.listener(|s, _, w, cx| {
                    if s.release(cx) {
                        w.remove_window();
                    }
                })),
            );
        div()
            .id("desktop-quick-look")
            .size_full()
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::key))
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(14.))
            .child(head)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.content.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .min_w_0()
                    .border_t_1()
                    .border_color(p.edge)
                    .px_4()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .truncate()
                    .child(row.path.clone()),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{json, snapshot};
    #[test]
    fn preview_preserves_unknown_and_empty_sizes_across_handoffs() {
        let mut a = json!({"path":r"D:\q\a.7z","isDir":false});
        for size in [None, Some(0_u64), Some(178)] {
            a["size"] = size.into();
            a["modified"] = 12345000.into();
            let (rows, _) = snapshot(&json!({"index":0,"items":[a]}), &[]).unwrap();
            let request = rows[0].preview_item();
            assert_eq!(request["size"].as_u64(), size);
            assert_eq!(request["modified"], 12345000);
        }
    }
    #[test]
    fn title_and_format_come_from_the_file_and_not_a_stale_caption() {
        let req = json!({"index":1,"items":[{"path":r"D:\q\dir","isDir":true},
            {"path":r"D:\q\新 文件.exe","name":"新 文件.txt","isDir":false}]});
        let (rows, pos) = snapshot(&req, &[r"D:\q".into()]).unwrap();
        assert_eq!(pos, 1);
        assert!(rows[0].dir);
        assert_eq!(rows[pos].name, "新 文件.exe");
        assert!(snapshot(&req, &[r"D:\q\dir".into()]).is_err());
        assert!(snapshot(&json!({"index":1,"items":[]}), &[]).is_err());
    }
}
