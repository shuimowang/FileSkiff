//! Standalone native text and city pickers for the desktop surface. Only
//! the parent process can modify the desktop layout.
mod location;
use super::{
    view::{Palette, action, glyph},
    *,
};
use serde::Deserialize;
use std::io::{self, Read, Write};

#[derive(Deserialize)]
struct Request {
    title: String,
    label: String,
    #[serde(default)]
    initial: String,
    #[serde(default)]
    placeholder: String,
    #[serde(default)]
    file: bool,
    #[serde(default)]
    weather: bool,
    language: Option<String>,
    dark: Option<bool>,
}

fn request(input: impl Read) -> Result<Request, String> {
    // The parent may wait for a reply with its write end still open. Read
    // exactly one bounded JSON object without waiting for an extra EOF.
    let stream = io::BufReader::new(input.take(64 * 1024));
    let item = serde_json::Deserializer::from_reader(stream)
        .into_iter::<Request>()
        .next()
        .and_then(Result::ok)
        .ok_or_else(|| "Invalid prompt request".to_owned())?;
    if [&item.title, &item.label, &item.initial, &item.placeholder]
        .iter()
        .any(|v| v.contains(['\0', '\r', '\n']))
    {
        return Err("Invalid prompt text".to_owned());
    }
    Ok(item)
}

fn selection_end(initial: &str, file: bool) -> usize {
    if file {
        Path::new(initial)
            .file_stem()
            .and_then(|v| v.to_str())
            .map_or(initial.len(), str::len)
    } else {
        initial.len()
    }
}

// Close, explicit cancellation and startup failure must never imply an
// affirmative answer. An intentionally cleared window title is distinct.
fn reply(value: Option<&str>) -> ! {
    let response = value.map_or(Value::Null, |v| json!({"value":v}));
    answer(response)
}
fn answer(response: Value) -> ! {
    let mut out = io::stdout().lock();
    let success = writeln!(out, "{response}")
        .and_then(|_| out.flush())
        .is_ok();
    drop(out);
    std::process::exit(if success { 0 } else { 8 })
}

struct Prompt {
    input: Entity<InputState>,
    label: String,
    palette: Palette,
}

impl Prompt {
    fn new(request: Request, dark: bool, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let end = selection_end(&request.initial, request.file);
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(request.placeholder)
                .default_value(request.initial)
        });
        cx.subscribe_in(&input, w, |s, _, e: &InputEvent, _, cx| {
            if matches!(e, InputEvent::PressEnter { .. }) && !s.input.read(cx).is_composing() {
                s.accept(cx);
            }
        })
        .detach();
        input.update(cx, |v, cx| {
            v.focus(w, cx);
            v.set_selected_range(0..end, cx);
        });
        Self {
            input,
            label: request.label,
            palette: Palette::new(dark),
        }
    }
    fn accept(&self, cx: &App) -> ! {
        let value = self.input.read(cx).value();
        reply(Some(value.as_ref()))
    }
}
impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .id("desktop-prompt")
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.ink)
            .font(appearance::interface_font())
            .text_size(px(appearance::BODY))
            .line_height(px(appearance::LINE))
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && !s.input.read(cx).is_composing() {
                    reply(None)
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap_3()
                    .px_5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(glyph("\u{e8ac}").text_color(p.active))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(2)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.label.clone()),
                            ),
                    )
                    .child(view::field(Input::new(&self.input), p)),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(60.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .px_5()
                    .border_t_1()
                    .border_color(p.edge)
                    .bg(p.panel)
                    .child(
                        action("cancel", t("取消", "Cancel"), p, false)
                            .min_w(px(86.))
                            .on_click(|_, _, _| reply(None)),
                    )
                    .child(
                        action("ok", t("确定", "OK"), p, true)
                            .min_w(px(86.))
                            .on_click(cx.listener(|s, _, _, cx| s.accept(cx))),
                    ),
            )
    }
}

pub(crate) fn run() -> Result<(), String> {
    let request = request(io::stdin().lock())?;
    crate::i18n::select(
        request
            .language
            .as_deref()
            .unwrap_or(crate::i18n::FOLLOW_SYSTEM),
    );
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        let dark = request.dark.unwrap_or_else(|| {
            matches!(
                cx.window_appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            )
        });
        crate::native_picker::appearance::change(
            if dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            None,
            cx,
        );
        let (display_id, bounds) = super::placement::standalone(
            cx,
            if request.weather {
                size(px(500.), px(458.))
            } else {
                size(px(426.), px(180.))
            },
        );
        let options = WindowOptions {
            display_id,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(request.title.clone().into()),
                ..Default::default()
            }),
            is_minimizable: false,
            is_resizable: false,
            ..Default::default()
        };
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                reply(None)
            }
        })
        .detach();
        let launch = cx.open_window(options, move |w, cx| {
            super::placement::center_new_window(w);
            if request.weather {
                let picker = cx.new(|cx| location::Picker::new(request, dark, w, cx));
                cx.new(|cx| Root::new(picker, w, cx))
            } else {
                let prompt = cx.new(|cx| Prompt::new(request, dark, w, cx));
                cx.new(|cx| Root::new(prompt, w, cx))
            }
        });
        cx.spawn(async move |cx| {
            if launch.await.is_err() {
                reply(None)
            }
            cx.update(|cx| cx.activate(true));
        })
        .detach();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{request, selection_end};

    #[test]
    fn filename_selection_matches_unicode_stem_and_dotfiles() {
        assert_eq!(selection_end("青屿📁.zip", true), "青屿📁".len());
        assert_eq!(selection_end("v1.zip.bak", true), 6);
        assert_eq!(selection_end("v1.zip", false), 6);
        assert_eq!(selection_end(".env", true), 4);
        assert_eq!(selection_end("", false), 0);
    }
    #[test]
    fn widget_title_placeholder_is_not_an_initial_value() {
        let input = br#"{"title":"A","label":"B","placeholder":"Folder widget"}"#;
        let prompt = request(&input[..]).unwrap();
        assert_eq!(prompt.placeholder, "Folder widget");
        assert!(prompt.initial.is_empty());
    }
    #[test]
    fn prompt_keeps_text_literal_and_cannot_read_unbounded_input() {
        let input = br#"{"title":"A","label":"B","initial":"%TEMP%/test","file":true,"dark":null}"#;
        assert_eq!(request(&input[..]).unwrap().initial, "%TEMP%/test");
        let invalid = br#"{"title":"A","label":"B","initial":"two\nrows"}"#;
        assert!(request(&invalid[..]).is_err());
        let too_long = format!(
            r#"{{"title":"A","label":"B","initial":"{}"}}"#,
            "x".repeat(65536)
        );
        assert!(request(too_long.as_bytes()).is_err());
    }
}
