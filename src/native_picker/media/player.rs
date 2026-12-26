//! Native media transport shared by the inspector and Space reader. Only the
//! current frame is retained and child processes are tied to the view's life.
use super::super::{
    keys::Scope,
    view::{Palette, action, glyph, hint_in, icon_button},
};
use super::{
    Control, Open, Status,
    client::{Client, Packet},
};
use crate::i18n::t;
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    path::Path,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
enum Slider {
    Seek,
    Volume,
}
#[derive(Default)]
struct Track(Rc<Cell<Bounds<Pixels>>>);
impl Track {
    fn fraction(&self, x: Pixels) -> f64 {
        let bounds = self.0.get();
        ((x - bounds.left()) / bounds.size.width.max(px(1.))).clamp(0., 1.) as f64
    }
}

pub(in super::super) struct Player {
    source: super::Source,
    video: bool,
    dark: bool,
    compact: bool,
    volume: f64,
    muted: bool,
    desired: bool,
    command_at: Option<Instant>,
    seek_at: Option<(u64, Instant)>,
    status: Status,
    frame: Option<Arc<RenderImage>>,
    client: Option<Client>,
    revision: u64,
    seek: Track,
    level: Track,
    drag: Option<(Slider, f64)>,
}
fn time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Player {
    pub(in super::super) fn new(
        source: super::Source,
        video: bool,
        dark: bool,
        compact: bool,
        autoplay: bool,
        levels: (f64, bool),
        cx: &mut Context<Self>,
    ) -> Self {
        let mut s = Self {
            source,
            video,
            dark,
            compact,
            volume: levels.0,
            muted: levels.1,
            desired: autoplay,
            command_at: None,
            seek_at: None,
            status: Status::default(),
            frame: None,
            client: None,
            revision: 0,
            seek: Track::default(),
            level: Track::default(),
            drag: None,
        };
        cx.on_release(|s, cx| {
            s.client = None;
            if let Some(old) = s.frame.take() {
                cx.drop_image(old, None);
            }
        })
        .detach();
        s.start(cx);
        s
    }
    pub(in super::super) fn layout(&mut self, compact: bool, dark: bool, cx: &mut Context<Self>) {
        self.compact = compact;
        self.dark = dark;
        self.drag = None;
        cx.notify();
    }
    pub(in super::super) fn levels(&self) -> (f64, bool) {
        (self.volume, self.muted)
    }
    fn start(&mut self, cx: &mut Context<Self>) {
        self.client = None;
        self.status = Status::default();
        self.command_at = None;
        self.seek_at = None;
        self.drag = None;
        self.revision = self.revision.wrapping_add(1);
        let id = self.revision;
        let bytes = match &self.source {
            super::Source::File(_) => None,
            super::Source::Member(_, data) => Some(data.clone()),
        };
        let open = Open {
            path: self.source.name().to_owned(),
            embedded: bytes.is_some(),
            video: self.video,
            autoplay: self.desired,
            volume: self.volume,
            muted: self.muted,
        };
        match Client::start(
            open,
            bytes,
            Duration::from_millis(if self.compact { 0 } else { 98 }),
        ) {
            Err(_) => {
                self.status.error =
                    Some(t("无法启动媒体预览。", "Could not start media preview.").to_owned())
            }
            Ok((client, rx)) => {
                self.client = Some(client);
                cx.spawn(async move |this, cx| {
                    while let Ok(next) = rx.recv().await {
                        if !this
                            .update(cx, |s, cx| {
                                if id != s.revision {
                                    return false;
                                }
                                s.accept(next, cx);
                                s.client.is_some()
                            })
                            .unwrap_or(false)
                        {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }
    fn accept(&mut self, packet: Packet, cx: &mut Context<Self>) {
        let Packet { state, image } = packet;
        if state.error.is_some() {
            self.client = None
        }
        let new_image = match (&self.frame, &image) {
            (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        if new_image {
            if let Some(old) = self.frame.take() {
                cx.drop_image(old, None)
            }
            self.frame = image;
        }
        let mut refresh = new_image
            || state.rate != self.status.rate
            || state.repeat != self.status.repeat
            || state.ready != self.status.ready
            || state.playing != self.status.playing
            || state.ended != self.status.ended
            || state.duration != self.status.duration
            || state.error.is_some()
            || state.position != self.status.position
            || state.seekable != self.status.seekable;
        if state.ready
            && self.command_at.is_none_or(|at| {
                self.desired == state.playing || at.elapsed() > Duration::from_millis(950)
            })
        {
            refresh |= self.desired != state.playing;
            self.desired = state.playing;
            self.command_at = None;
        }
        if self.seek_at.is_some_and(|(ms, at)| {
            state.position.abs_diff(ms) < 360 || at.elapsed() > Duration::from_millis(950)
        }) {
            self.seek_at = None;
            refresh = true;
        }
        self.status = state;
        if refresh {
            cx.notify()
        }
    }
    fn send(&self, c: Control) -> bool {
        self.client.as_ref().is_some_and(|client| client.send(c))
    }
    pub(in super::super) fn pause(&mut self, cx: &mut Context<Self>) {
        self.play(false, cx);
    }
    fn play(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.send(Control::Playing(on)) {
            self.desired = on;
            self.command_at = Some(Instant::now());
            cx.notify();
        }
    }
    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.status.error.is_some() {
            self.desired = true;
            self.start(cx);
            return;
        }
        self.play(!self.desired, cx)
    }
    fn mute(&mut self, cx: &mut Context<Self>) {
        if self.volume <= 0. {
            self.volume = 0.65;
            self.send(Control::Volume(self.volume));
            self.muted = true;
        }
        if self.send(Control::Mute(!self.muted)) {
            self.muted = !self.muted;
            cx.notify();
        }
    }
    fn displayed(&self) -> u64 {
        let pos = match self.drag {
            Some((Slider::Seek, v)) => (v * self.status.duration as f64).round() as u64,
            _ => self
                .seek_at
                .map(|pair| pair.0)
                .unwrap_or(self.status.position),
        };
        if self.status.duration > 0 {
            pos.min(self.status.duration)
        } else {
            pos
        }
    }
    fn seek(&mut self, ms: u64, cx: &mut Context<Self>) {
        if !self.status.seekable || self.status.duration == 0 {
            return;
        }
        let pos = ms.min(self.status.duration.saturating_sub(1));
        if self.send(Control::Seek(pos)) {
            self.seek_at = Some((pos, Instant::now()));
            cx.notify();
        }
    }
    fn skip(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.seek(self.displayed().saturating_add_signed(delta), cx)
    }
    fn speed(&mut self, forward: bool) {
        if !self.status.ready {
            return;
        }
        let at = super::RATES
            .iter()
            .position(|r| (r - self.status.rate).abs() < 0.001)
            .unwrap_or(2);
        let n = super::RATES.len();
        let next = if forward {
            (at + 1) % n
        } else {
            (at + n - 1) % n
        };
        self.send(Control::Rate(super::RATES[next]));
    }
    fn repeat(&mut self) {
        if self.status.ready {
            self.send(Control::Repeat(!self.status.repeat));
        }
    }
    pub(in super::super) fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let m = e.keystroke.modifiers;
        if m.control || m.alt || m.platform || m.shift {
            return false;
        }
        match e.keystroke.key.as_str() {
            "k" => {
                if !e.is_held {
                    self.toggle(cx)
                }
            }
            "m" => {
                if !e.is_held {
                    self.mute(cx)
                }
            }
            "[" | "bracketleft" => {
                if !e.is_held {
                    self.speed(false)
                }
            }
            "]" | "bracketright" => {
                if !e.is_held {
                    self.speed(true)
                }
            }
            "r" => {
                if !e.is_held {
                    self.repeat()
                }
            }
            "j" => self.skip(-5000, cx),
            "l" => self.skip(5000, cx),
            _ => return false,
        }
        true
    }
    fn track(&self, kind: Slider) -> &Track {
        if kind == Slider::Seek {
            &self.seek
        } else {
            &self.level
        }
    }
    fn finish(&mut self, kind: Slider, x: Pixels, cx: &mut Context<Self>) {
        if !self.drag.is_some_and(|(which, _)| kind == which) {
            return;
        }
        self.drag = None;
        let v = self.track(kind).fraction(x);
        if kind == Slider::Seek {
            self.seek((self.status.duration as f64 * v).round() as u64, cx)
        } else if self.send(Control::Volume(v)) {
            self.volume = v;
            if self.muted && v > 0. {
                self.send(Control::Mute(false));
                self.muted = false;
            }
        }
        cx.notify();
    }
    fn slider(&self, kind: Slider, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let seek = kind == Slider::Seek;
        let track = self.track(kind).0.clone();
        let enabled = !seek || (self.status.seekable && self.status.duration > 0);
        let ratio = match self.drag {
            Some((which, v)) if which == kind => v,
            _ if seek => self.displayed() as f64 / self.status.duration.max(1) as f64,
            _ if self.muted => 0.,
            _ => self.volume,
        }
        .clamp(0., 1.) as f32;
        let accent = p.active;
        div()
            .id(if seek { "scrubber" } else { "volume" })
            .relative()
            .h(px(22.))
            .flex_none()
            .when(seek, |d| d.w_full())
            .when(!seek, |d| d.w(px(88.)))
            .when(!enabled, |d| d.opacity(0.4))
            .when(enabled, |d| d.cursor_pointer())
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(9.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(p.edge)
                    .child(div().h_full().w(relative(ratio)).rounded_full().bg(accent)),
            )
            .when(enabled, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(relative(ratio))
                        .ml(px(-5.))
                        .top(px(6.))
                        .rounded_full()
                        .size(px(10.))
                        .bg(accent),
                )
            })
            .child(canvas(|_, _, _| (), move |bounds, _, _, _| track.set(bounds)).size_full())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, ev: &MouseDownEvent, _, cx| {
                    if enabled {
                        s.drag = Some((kind, s.track(kind).fraction(ev.position.x)));
                        cx.notify();
                    }
                    cx.stop_propagation();
                }),
            )
            .on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, _, cx| {
                if !s.drag.is_some_and(|(k, _)| k == kind) {
                    return;
                }
                s.drag = if ev.pressed_button == Some(MouseButton::Left) {
                    Some((kind, s.track(kind).fraction(ev.position.x)))
                } else {
                    None
                };
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, _, cx| s.finish(kind, e.position.x, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |s, e: &MouseUpEvent, _, cx| s.finish(kind, e.position.x, cx)),
            )
    }

    fn controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let muted = self.muted || self.volume == 0.;
        let replay = self.status.ended && !self.desired;
        let (icon, title) = if replay {
            ("\u{e72c}", t("重播", "Replay"))
        } else if self.desired {
            ("\u{e769}", t("暂停", "Pause"))
        } else {
            ("\u{e768}", t("播放", "Play"))
        };
        let play = div()
            .id("play")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .size(px(if self.compact { 28. } else { 36. }))
            .bg(p.active)
            .text_color(p.on_active)
            .cursor_pointer()
            .hover(|d| d.opacity(0.85))
            .child(glyph(icon))
            .tooltip(hint_in(Scope::Media, title, "K"))
            .on_click(cx.listener(|s, _, _, cx| s.toggle(cx)));
        let mut row =
            div()
                .flex()
                .items_center()
                .gap_2()
                .h(px(if self.compact { 32. } else { 40. }));
        if !self.compact {
            row = row.child(
                button(
                    "earlier",
                    "\u{e892}",
                    t("后退 5 秒", "Back 5 seconds"),
                    "J",
                    p,
                )
                .on_click(cx.listener(|s, _, _, cx| s.skip(-5000, cx))),
            );
        }
        row = row.child(play);
        if !self.compact {
            row = row.child(
                button(
                    "later",
                    "\u{e893}",
                    t("前进 5 秒", "Forward 5 seconds"),
                    "L",
                    p,
                )
                .on_click(cx.listener(|s, _, _, cx| s.skip(5000, cx))),
            );
        }
        row = row
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_family("Consolas")
                    .text_size(px(if self.compact { 12. } else { 14. }))
                    .child(format!(
                        "{} / {}",
                        time(self.displayed()),
                        time(self.status.duration)
                    )),
            )
            .when(!self.compact, |d| {
                let rate = if self.status.rate > 0. {
                    (self.status.rate * 100.).round() / 100.
                } else {
                    1.
                };
                let looping = self.status.repeat;
                d.child(
                    div()
                        .id("media-rate")
                        .flex_none()
                        .h(px(32.))
                        .w(px(57.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .text_size(px(13.))
                        .cursor_pointer()
                        .text_color(if rate == 1. { p.ink } else { p.active })
                        .hover(move |h| h.bg(p.over))
                        .child(format!("{rate}×"))
                        .tooltip(hint_in(
                            Scope::Media,
                            t("切换播放速度", "Change playback speed"),
                            "[ / ]",
                        ))
                        .on_click(cx.listener(|s, _, _, _| s.speed(true))),
                )
                .child(
                    button(
                        "repeat",
                        "\u{e8ee}",
                        if looping {
                            t("关闭循环播放", "Stop repeating")
                        } else {
                            t("循环播放", "Repeat")
                        },
                        "R",
                        p,
                    )
                    .when(looping, |d| d.bg(p.soft).text_color(p.active))
                    .on_click(cx.listener(|s, _, _, _| s.repeat())),
                )
            })
            .child(
                button(
                    "mute",
                    if muted { "\u{e74f}" } else { "\u{e995}" },
                    if muted {
                        t("取消静音", "Unmute")
                    } else {
                        t("静音", "Mute")
                    },
                    "M",
                    p,
                )
                .on_click(cx.listener(|s, _, _, cx| s.mute(cx))),
            );
        if !self.compact {
            let value = if let Some((Slider::Volume, v)) = self.drag {
                v
            } else if self.muted {
                0.
            } else {
                self.volume
            };
            row = row.child(self.slider(Slider::Volume, p, cx)).child(
                div()
                    .w(px(39.))
                    .text_right()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(format!("{:.0}%", value * 100.)),
            );
        }
        div()
            .flex_none()
            .flex()
            .flex_col()
            .px(px(if self.compact { 12. } else { 20. }))
            .pb_2()
            .pt_1()
            .bg(p.bg)
            .child(self.slider(Slider::Seek, p, cx))
            .child(row)
    }
    fn poster(&self, p: Palette) -> Div {
        let file = Path::new(self.source.name());
        let label = file
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let ext = file
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase();
        let mut body = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .px_3()
            .gap_3()
            .text_color(p.ink);
        if !self.status.ready {
            return body.child(
                div()
                    .text_color(p.dim)
                    .text_size(px(13.))
                    .child(t("正在打开媒体…", "Opening media…")),
            );
        }
        let edge = if self.compact { 54. } else { 112. };
        body = body.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(edge))
                .rounded_full()
                .bg(p.soft)
                .child(
                    glyph(if self.video { "\u{e714}" } else { "\u{e8d6}" })
                        .text_color(p.active)
                        .text_size(px(edge * 0.41)),
                ),
        );
        if !self.compact {
            body = body.child(
                div()
                    .max_w(relative(0.93))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(20.))
                    .child(label),
            );
        }
        body.child(div().text_size(px(13.)).text_color(p.dim).child(format!(
            "{}   ·   {}",
            ext,
            time(self.status.duration)
        )))
    }
}
fn button(
    id: &'static str,
    sym: &'static str,
    label: &'static str,
    key: &'static str,
    p: Palette,
) -> Stateful<Div> {
    let command = match id {
        "earlier" | "later" => div()
            .id(id)
            .w(px(34.))
            .h(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(p.ink)
            .hover(move |d| d.text_color(p.active).bg(p.over))
            .child(if id == "earlier" { "−5s" } else { "+5s" }),
        _ => icon_button(id, sym, p),
    };
    command.tooltip(hint_in(Scope::Media, label, key))
}
impl Render for Player {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let mut view = div()
            .size_full()
            .flex()
            .flex_col()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .bg(p.panel)
            .text_color(p.ink)
            .when(self.compact, |d| {
                d.rounded_lg().border_1().border_color(p.edge)
            });
        if let Some(message) = &self.status.error {
            return view.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .px_4()
                    .child(glyph("\u{ea39}").text_size(px(24.)).text_color(p.dim))
                    .child(
                        div()
                            .text_center()
                            .text_size(px(13.))
                            .child(message.clone()),
                    )
                    .child(
                        action("retry", t("重试", "Retry"), p, false)
                            .on_click(cx.listener(|s, _, _, cx| s.start(cx))),
                    ),
            );
        }
        let mut screen = div()
            .id("media-screen")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(|s, _, _, cx| s.toggle(cx)));
        if let Some(image) = &self.frame {
            let image = image.clone();
            screen = screen.bg(rgb(0x080a0e)).child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        let rect = ObjectFit::Contain.get_bounds(bounds, image.size(0));
                        let _ = w.paint_image(bounds, rect, Default::default(), image, 0, false);
                    },
                )
                .size_full(),
            );
        } else {
            screen = screen.child(self.poster(p));
        }
        view = view.child(screen).child(self.controls(p, cx));
        view
    }
}
#[cfg(test)]
mod tests {
    use super::time;
    #[test]
    fn duration_labels_do_not_wrap_at_one_hour() {
        assert_eq!(time(0), "0:00");
        assert_eq!(time(59999), "0:59");
        assert_eq!(time(3601000), "1:00:01");
    }
}
