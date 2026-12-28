//! A bounded native viewer with opt-in text editing. Image transformations operate only on
//! rasterized worker output. No original file handles or executable HTML.
use super::*;
mod output;
use crate::native_picker::folder_dialog;
use crate::native_picker::keys::{self, Scope};
use gpui_component::{
    input::{Input, InputEvent, InputState},
    scroll::Scrollbar,
    tooltip::Tooltip,
};
use output::Output;
use std::borrow::Cow;

pub(super) struct Reader {
    zoom: f32,
    pan: Point<Pixels>,
    grip: Option<Point<Pixels>>,
    viewport: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    turns: u8,
    wanted_turns: u8,
    revision: u64,
    pub(super) rotated: Option<Arc<RenderImage>>,
    query: Option<Entity<InputState>>,
    pub(super) restore: Option<FocusHandle>,
    pub(super) lines: UniformListScrollHandle,
    pub(super) matches: Vec<usize>,
    pub(super) current: usize,
    pub(super) query_rev: u64,
    pub(super) plain: plain::Selection,
    pending: bool,
    output: Option<Output>,
    folder_lease: Option<Arc<folder_dialog::Lease>>,
    saved_path: Option<String>,
    pub(super) widest: usize,
}
impl Default for Reader {
    fn default() -> Self {
        Self {
            zoom: 1.,
            pan: Default::default(),
            grip: None,
            viewport: Default::default(),
            turns: 0,
            wanted_turns: 0,
            revision: 0,
            rotated: None,
            query: None,
            restore: None,
            lines: UniformListScrollHandle::new(),
            matches: Vec::new(),
            current: 0,
            query_rev: 0,
            plain: Default::default(),
            pending: false,
            output: None,
            folder_lease: None,
            saved_path: None,
            widest: 0,
        }
    }
}

// Paint into the *measured* viewport. Sizing an image inside a flexible
// scroller lets the bitmap's aspect ratio enlarge the layout after rotation.
fn fitted(
    bounds: Bounds<Pixels>,
    source: Size<DevicePixels>,
    zoom: f32,
    pan: Point<Pixels>,
) -> Bounds<Pixels> {
    if bounds.size.width <= px(16.) || bounds.size.height <= px(16.) {
        return bounds;
    }
    let inner = bounds.inset(px(8.));
    let size = ObjectFit::Contain
        .get_bounds(inner, source)
        .size
        .map(|x| x * zoom);
    let limit = |x: Pixels| x.max(px(0.)) * 0.5;
    let dx = limit(size.width - inner.size.width);
    let dy = limit(size.height - inner.size.height);
    let shift = point(pan.x.clamp(-dx, dx), pan.y.clamp(-dy, dy));
    Bounds::new(
        inner.center() - point(size.width * 0.5, size.height * 0.5) + shift,
        size,
    )
}
impl Reader {
    fn reset_frame(&mut self) {
        self.pan = Point::default();
        self.grip = None;
        self.zoom = 1.;
    }
}
impl Line {
    pub(super) fn as_text(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Entry(s, _) | Self::Text(s, _) => s.as_str().into(),
            Self::Cells(c) => c.join("\t").into(),
        }
    }
}

impl Page {
    fn copy_string(&self) -> String {
        self.text.as_deref().map(str::to_owned).unwrap_or_else(|| {
            self.lines
                .iter()
                .map(Line::as_text)
                .collect::<Vec<_>>()
                .join("\r\n")
        })
    }
    pub(super) fn widest(&self) -> usize {
        self.lines
            .iter()
            .enumerate()
            .max_by_key(|(_, line)| match line {
                Line::Text(s, _) | Line::Entry(s, _) => s.len(),
                Line::Cells(c) => c.len() * 145,
            })
            .map_or(0, |(i, _)| i)
    }
}

fn rotate_pixels(src: &[u8], w: usize, h: usize, turns: u8) -> Option<(Vec<u8>, usize, usize)> {
    if w == 0 || h == 0 || w.max(h) > 2400 || w * h * 4 != src.len() || !(1..=3).contains(&turns) {
        return None;
    }
    // RenderImage and the GPUI atlas both use BGRA. A rotation is a
    // permutation of complete pixels; don't encode/decode a PNG to do it.
    let mut out = vec![0; src.len()];
    let (pixels, _) = src.as_chunks::<4>();
    let (dest, _) = out.as_chunks_mut::<4>();
    if turns == 2 {
        for (to, from) in dest.iter_mut().zip(pixels.iter().rev()) {
            *to = *from;
        }
        return Some((out, w, h));
    }
    // Traverse short strips to keep the transpose inside the CPU cache.
    for top in (0..h).step_by(32) {
        let bottom = h.min(top + 32);
        for x in 0..w {
            let line = if turns == 1 { x } else { w - 1 - x };
            let row = &mut dest[line * h..(line + 1) * h];
            for y in top..bottom {
                row[if turns == 1 { h - 1 - y } else { y }] = pixels[y * w + x];
            }
        }
    }
    Some((out, h, w))
}

fn rotate(source: &RenderImage, turns: u8) -> Option<Arc<RenderImage>> {
    let size = source.size(0);
    let (bgra, w, h) = rotate_pixels(
        source.as_bytes(0)?,
        size.width.0 as usize,
        size.height.0 as usize,
        turns,
    )?;
    let bitmap = image::RgbaImage::from_raw(w as u32, h as u32, bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(bitmap)])))
}

impl Inspector {
    pub(super) fn visible_badge(&self) -> String {
        if let Some((w, h)) = self.page.image_size
            && self.full.as_ref().is_some_and(|state| state.turns % 2 == 1)
        {
            format!("{h} × {w}")
        } else {
            self.page.badge.clone()
        }
    }

    pub(in super::super) fn new_full(
        dark: bool,
        roots: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self::new(dark, roots, cx);
        view.full = Some(Reader::default());
        view
    }
    pub(in super::super) fn set_dark(&mut self, dark: bool, cx: &mut Context<Self>) {
        if self.dark != dark {
            self.dark = dark;
            if let Some(player) = &self.player {
                player.update(cx, |p, cx| p.layout(self.full.is_none(), dark, cx));
            }
            cx.notify();
        }
    }
    pub(super) fn reset_full(&mut self, cx: &mut Context<Self>) {
        if let Some(reader) = &mut self.full {
            if let Some(rotated) = reader.rotated.take() {
                cx.drop_image(rotated, None);
            }
            *reader = Reader::default();
        }
    }
    fn zoom(&mut self, multiplier: f32, cx: &mut Context<Self>) {
        self.zoom_at(multiplier, None, cx);
    }
    fn zoom_at(&mut self, multiplier: f32, pointer: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(reader) = &mut self.full else { return };
        let Some(source) = reader.rotated.as_ref().or(self.page.image.as_ref()) else {
            return;
        };
        if multiplier == 0. {
            reader.reset_frame();
            if let Some(rotated) = reader.rotated.take() {
                cx.drop_image(rotated, None);
            }
            reader.turns = 0;
            reader.wanted_turns = 0;
            self.copied = false;
            reader.pending = false;
            reader.revision = reader.revision.wrapping_add(1);
        } else {
            let viewport = reader.viewport.get();
            let anchor = pointer.unwrap_or(viewport.center()) - viewport.center();
            let zoom = (reader.zoom * multiplier).clamp(0.25, 6.);
            let ratio = zoom / reader.zoom;
            let offset = anchor + (reader.pan - anchor) * ratio;
            reader.pan =
                fitted(viewport, source.size(0), zoom, offset).center() - viewport.center();
            reader.zoom = zoom;
            reader.grip = None;
        }
        cx.notify();
    }
    fn rotate(&mut self, step: u8, cx: &mut Context<Self>) {
        if let Some(reader) = self.full.as_mut()
            && self.page.image.is_some()
        {
            self.copied = false;
            reader.wanted_turns = (reader.wanted_turns + step) % 4;
            self.apply_rotation(cx);
        }
    }

    // Keep at most one raster job active. A second press still counts,
    // even when it arrives while the first job is in progress.
    fn apply_rotation(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = &mut self.full else {
            return;
        };
        let Some(image) = self.page.image.clone() else {
            return;
        };
        if reader.pending || reader.turns == reader.wanted_turns {
            return;
        }
        let turns = reader.wanted_turns;
        if turns == 0 {
            if let Some(old) = reader.rotated.take() {
                cx.drop_image(old, None);
            }
            reader.turns = 0;
            reader.reset_frame();
            cx.notify();
            return;
        }
        reader.pending = true;
        reader.revision = reader.revision.wrapping_add(1);
        let token = reader.revision;
        let epoch = self.epoch.load(Ordering::Relaxed);
        let task = cx.background_spawn(async move { rotate(&image, turns) });
        cx.spawn(async move |this, cx| {
            let rotated = task.await;
            let _ = this.update(cx, |s, cx| {
                let Some(reader) = &mut s.full else {
                    return;
                };
                if s.epoch.load(Ordering::Relaxed) != epoch || reader.revision != token {
                    return;
                }
                reader.pending = false;
                if reader.wanted_turns != turns {
                    // An intermediate frame would briefly show a direction the
                    // user already skipped. Start at most one follow-up job.
                    drop(rotated);
                    s.apply_rotation(cx);
                    cx.notify();
                    return;
                }
                if let Some(image) = rotated {
                    if let Some(old) = reader.rotated.replace(image) {
                        cx.drop_image(old, None);
                    }
                    reader.turns = turns;
                    reader.reset_frame();
                } else {
                    reader.wanted_turns = reader.turns;
                    s.error = Some(t("无法显示预览", "Preview could not be displayed").to_owned());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn reset_page_frame(&mut self, cx: &mut Context<Self>) {
        if let Some(r) = &mut self.full {
            r.revision = r.revision.wrapping_add(1);
            r.pending = false;
            r.turns = 0;
            r.wanted_turns = 0;
            if let Some(old) = r.rotated.take() {
                cx.drop_image(old, None);
            }
            r.reset_frame();
            if self.page.slide_stamp.is_some() {
                r.widest = self.page.widest();
                r.lines.scroll_to_item_strict(0, ScrollStrategy::Top);
                if r.query.is_some() {
                    self.update_search(cx);
                }
            }
        }
    }
    pub(super) fn set_pdf_matches(&mut self, positions: Vec<usize>, cx: &mut Context<Self>) {
        let Some(r) = self.full.as_mut().filter(|v| v.query.is_some()) else {
            return;
        };
        r.current = 0;
        r.matches = positions;
        if let Some(&page) = r.matches.first() {
            self.navigate_page(page, cx)
        }
    }
    pub(super) fn page_by(&mut self, next: bool, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        if self.page.paged() {
            let i = self.paging.pending.unwrap_or(self.page.current);
            let next = if next { i + 1 } else { i.saturating_sub(1) };
            if i != next && next < self.page.total {
                self.navigate_page(next, cx);
            }
            return;
        }
        if self.page.total > 1 {
            let i = self.page.current;
            if next && i + 1 < self.page.total {
                self.fetch(i + 1, self.page.sheet_stamp.clone(), cx);
            } else if !next && i > 0 {
                self.fetch(i - 1, self.page.sheet_stamp.clone(), cx);
            }
        } else if self.page.has_lines() {
            let reader = self.full.as_ref().unwrap();
            let length = self
                .page
                .text
                .as_ref()
                .map_or(self.page.lines.len(), |d| reader.plain.count(d));
            let geometry =
                crate::native_picker::row_metrics::RowMetrics::measure(&reader.lines, length, 26.);
            let target = if next {
                (geometry.first + geometry.step).min(length - 1)
            } else {
                geometry.first.saturating_sub(geometry.step)
            };
            reader
                .lines
                .scroll_to_item_strict(target, ScrollStrategy::Top);
            cx.notify();
        }
    }
    fn copy_text(&mut self, cx: &mut Context<Self>) {
        if self.paging.pending.is_some() {
            return;
        }
        if self.page.grid.is_some() {
            self.copy_cells(cx);
            return;
        }
        if self.page.pdf_stamp.is_some() {
            self.copy_pdf_page(cx);
            return;
        }
        if let (Some(doc), Some(r)) = (&self.page.text, &self.full)
            && let Some(content) = r.plain.selected(doc)
        {
            if !content.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(content.to_owned()));
                self.copied = true;
            }
            cx.notify();
            return;
        }
        if self.member.is_none() && self.page.copy_source {
            self.copy_source(cx);
            return;
        }
        if self.page.has_lines() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.page.copy_string()));
            self.copied = true;
            cx.notify();
        }
    }
    fn update_search(&mut self, cx: &mut Context<Self>) {
        let Some(reader) = &mut self.full else {
            return;
        };
        reader.current = 0;
        reader.matches.clear();
        reader.query_rev = reader.query_rev.wrapping_add(1);
        if self.page.text.is_some() {
            let query = reader
                .query
                .as_ref()
                .map(|f| f.read(cx).value().to_string())
                .unwrap_or_default();
            self.search_plain(query, cx);
            return;
        }
        if self.page.grid.is_some() {
            let text = reader
                .query
                .as_ref()
                .map(|f| f.read(cx).value().trim().to_owned())
                .unwrap_or_default();
            self.find_sheet(text, cx);
            return;
        }
        if self.page.pdf_stamp.is_some() {
            let text = reader
                .query
                .as_ref()
                .map(|f| f.read(cx).value().trim().to_owned())
                .unwrap_or_default();
            self.find_pdf(text, cx);
            return;
        }
        let token = reader.query_rev;
        let epoch = self.epoch.load(Ordering::Relaxed);
        let rows = self.page.search_rows.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(110))
                .await;
            let Ok(Some(term)) = this.read_with(cx, |s, cx| {
                let r = s.full.as_ref()?;
                if s.epoch.load(Ordering::Relaxed) != epoch || r.query_rev != token {
                    return None;
                }
                Some(r.query.as_ref()?.read(cx).value().trim().to_lowercase())
            }) else {
                return;
            };
            if term.is_empty() {
                return;
            }
            let matches = cx
                .background_spawn(async move {
                    rows.iter()
                        .enumerate()
                        .filter_map(|(i, s)| s.contains(&term).then_some(i))
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                let Some(reader) = &mut s.full else {
                    return;
                };
                if s.epoch.load(Ordering::Relaxed) != epoch
                    || reader.query_rev != token
                    || reader.query.is_none()
                {
                    return;
                }
                reader.matches = matches;
                if let Some(i) = reader.matches.first() {
                    reader.lines.scroll_to_item(*i, ScrollStrategy::Center);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn open_find(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.page.has_lines() && self.page.pdf_stamp.is_none() && self.page.grid.is_none() {
            return;
        }
        let reader = self.full.as_mut().unwrap();
        let field = reader.query.get_or_insert_with(|| {
            reader.restore = w.focused(cx);
            let input = cx.new(|cx| InputState::new(w, cx).placeholder(t("查找", "Find")));
            cx.subscribe_in(&input, w, |s, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => s.update_search(cx),
                InputEvent::PressEnter { shift, .. } => s.find_next(*shift, cx),
                _ => (),
            })
            .detach();
            input
        });
        field.update(cx, |i, cx| {
            i.focus(w, cx);
            i.select_all(w, cx);
        });
        cx.notify();
    }
    pub(super) fn close_find(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.clear_pdf_search();
        self.grid.clear_find();
        let reader = self.full.as_mut().unwrap();
        if let Some(old) = reader.restore.take() {
            old.focus(w, cx);
        }
        reader.query_rev = reader.query_rev.wrapping_add(1);
        reader.query = None;
        reader.plain.clear_find();
        reader.matches.clear();
        reader.current = 0;
        cx.notify();
    }
    fn find_next(&mut self, prev: bool, cx: &mut Context<Self>) {
        let reader = self.full.as_mut().unwrap();
        let n = reader.matches.len();
        if n > 0 {
            reader.current = if prev {
                (reader.current + n - 1) % n
            } else {
                (reader.current + 1) % n
            };
            if self.page.grid.is_some() {
                let current = reader.current;
                self.grid_hit(current, cx);
                cx.notify();
                return;
            }
            if self.page.pdf_stamp.is_some() {
                let target = reader.matches[reader.current];
                self.navigate_page(target, cx);
                cx.notify();
                return;
            }
            let mark = reader.matches[reader.current];
            if let Some(doc) = &self.page.text {
                reader.plain.reset_selected();
                self.copied = false;
                reader.lines.scroll_to_item_strict(
                    reader.plain.index_of(doc, mark),
                    ScrollStrategy::Center,
                );
            } else {
                reader.lines.scroll_to_item(mark, ScrollStrategy::Center);
            }
            cx.notify();
        }
    }
    // Resolve once for the entire preview, including the enclosing viewer's
    // navigation. A translated key must not be translated again by the player.
    pub(in super::super) fn preview_event<'a>(
        &self,
        e: &'a KeyDownEvent,
        w: &Window,
        cx: &App,
    ) -> Option<Cow<'a, KeyDownEvent>> {
        let query = self.full.as_ref().and_then(|reader| reader.query.as_ref());
        let typing = query.is_some_and(|field| field.read(cx).focus_handle(cx).is_focused(w));
        let editing = self.editing();
        keys::route(e, cx, |scope, slot| {
            if editing {
                return scope == Scope::Preview && matches!(slot, "Ctrl+S" | "Ctrl+Shift+S");
            }
            if scope == Scope::Preview && slot == "Ctrl+G" {
                return self.page.text.as_ref().is_some_and(|d| d.len_lines() > 0)
                    || self.page.grid.is_some()
                    || (self.page.paged() && self.page.total > 1);
            }
            if self.jump.input.is_some() {
                return false;
            }
            if typing {
                return scope == Scope::Preview && matches!(slot, "Ctrl+F" | "F3" | "Shift+F3");
            }
            match scope {
                Scope::Main => slot == "Space",
                Scope::Media => self.has_media(),
                Scope::Image => {
                    self.page.image.is_some()
                        && !self.has_media()
                        && (slot != "Ctrl+Shift+S" || self.can_output_image())
                }
                Scope::Preview => match slot {
                    "Ctrl+S" | "Ctrl+Shift+S" => false,
                    "Ctrl+F" => {
                        self.page.has_lines()
                            || self.page.pdf_stamp.is_some()
                            || self.page.grid.is_some()
                    }
                    "Ctrl+Home" | "Ctrl+End" | "Shift+↑" | "Shift+↓" => {
                        self.page.text.is_some()
                    }
                    "Alt+PageDown" | "Alt+PageUp" => self.page.grid.is_some(),
                    "Ctrl+C" => {
                        self.page.has_lines()
                            || self.can_output_image()
                            || self.page.pdf_stamp.is_some()
                    }
                    "Ctrl+E" => self.editable(),
                    "F3" | "Shift+F3" => query.is_some(),
                    "PageUp" | "PageDown" => self.page.total > 1 || self.page.has_lines(),
                    _ => true,
                },
                _ => false,
            }
        })
    }

    pub(in super::super) fn full_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(player) = &self.player {
            let handled = player.update(cx, |p, cx| p.key(e, cx));
            if handled {
                cx.stop_propagation();
            }
            return handled;
        }
        let Some(reader) = self.full.as_ref() else {
            return false;
        };
        if self.editing() {
            self.editor_key(e, w, cx);
            return true;
        }
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let ctrl = m.control && !m.shift && !m.alt && !m.platform;
        let plain = !m.control && !m.alt && !m.platform;
        if key == "g"
            && ctrl
            && (self.page.text.as_ref().is_some_and(|d| d.len_lines() > 0)
                || self.page.grid.is_some()
                || self.page.paged() && self.page.total > 1)
        {
            self.start_jump(w, cx);
        } else if self.jump.input.is_some() {
            if key == "escape" {
                self.end_jump(w, cx);
                cx.stop_propagation();
            }
            return true;
        } else if key == "f"
            && ctrl
            && (self.page.has_lines() || self.page.pdf_stamp.is_some() || self.page.grid.is_some())
        {
            self.open_find(w, cx);
        } else if reader.query.is_some() && key == "escape" {
            self.close_find(w, cx);
        } else if key == "f3" && plain && reader.query.is_some() {
            self.find_next(m.shift, cx);
        } else if reader
            .query
            .as_ref()
            .is_some_and(|field| field.read(cx).focus_handle(cx).is_focused(w))
        {
            return true;
        } else if key == "escape" && self.page.text.is_some() && reader.plain.line().is_some() {
            self.full.as_mut().unwrap().plain.reset_selected();
            self.copied = false;
            cx.notify();
            cx.stop_propagation();
            return true;
        } else if self.page.grid.is_some() && self.grid_key(key, m, cx)
            || self.page.text.is_some() && self.plain_key(key, m, cx)
        {
            cx.stop_propagation();
            return true;
        } else if key == "e" && ctrl && self.editable() {
            if !e.is_held {
                self.close_find(w, cx);
                self.edit_text(w, cx);
            }
        } else if key == "c" && ctrl && (self.page.has_lines() || self.page.pdf_stamp.is_some()) {
            if !e.is_held {
                self.copy_text(cx);
            }
        } else if key == "c" && ctrl && self.can_output_image() {
            if !e.is_held {
                self.output_image(Output::Copy, cx);
            }
        } else if key == "s"
            && m.control
            && m.shift
            && !m.platform
            && !m.alt
            && self.can_output_image()
        {
            if !e.is_held {
                self.output_image(Output::Save, cx);
            }
        } else if plain {
            match key {
                "pagedown" => self.page_by(true, cx),
                "pageup" => self.page_by(false, cx),
                "=" | "+" | "add" => self.zoom(1.25, cx),
                "-" | "subtract" => self.zoom(0.8, cx),
                "0" => self.zoom(0., cx),
                "r" if !e.is_held => self.rotate(if m.shift { 3 } else { 1 }, cx),
                _ => return false,
            }
        } else {
            return false;
        }
        cx.stop_propagation();
        true
    }
}

fn tool(
    id: &'static str,
    icon: &'static str,
    title: &'static str,
    key: &'static str,
    p: Palette,
) -> Stateful<Div> {
    let scope = match id {
        "zoom-out" | "zoom-in" | "rotate" | "fit" | "save-picture" => Scope::Image,
        _ => Scope::Preview,
    };
    icon_button(id, icon, p).tooltip(crate::native_picker::view::hint_in(scope, title, key))
}
impl Inspector {
    fn controls(&self, p: Palette, cx: &Context<Self>) -> Div {
        let state = self.full.as_ref().unwrap();
        let image = self.page.image.is_some();
        let pdf = self.page.pdf_stamp.is_some();
        let sheet = self.page.grid.is_some();
        let has_text = self.page.has_lines() || pdf || sheet;
        let mut bar = div()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .flex_none()
            .h(px(40.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .text_color(p.dim)
            .text_size(px(12.))
            .child(self.page_buttons(p, cx).min_w_0().flex_1());
        if image {
            let zoom = (state.zoom * 100.).round() as i32;
            bar = bar
                .child(
                    tool("zoom-out", "\u{e71f}", t("缩小", "Zoom out"), "−", p)
                        .on_click(cx.listener(|s, _, _, cx| s.zoom(0.8, cx))),
                )
                .child(
                    div()
                        .w(px(48.))
                        .text_center()
                        .text_color(p.ink)
                        .child(format!("{zoom}%")),
                )
                .child(
                    tool("zoom-in", "\u{e71e}", t("放大", "Zoom in"), "+", p)
                        .on_click(cx.listener(|s, _, _, cx| s.zoom(1.25, cx))),
                )
                .child(div().w(px(1.)).h(px(16.)).mx_1().bg(p.edge))
                .child(
                    tool(
                        "rotate",
                        "\u{e7ad}",
                        t("向右旋转 90°", "Rotate right 90°"),
                        "R",
                        p,
                    )
                    .when(state.pending, |d| d.text_color(p.active))
                    .on_click(cx.listener(|s, _, _, cx| s.rotate(1, cx))),
                )
                .child(
                    tool(
                        "fit",
                        "\u{e9a6}",
                        t("重置缩放和旋转", "Reset zoom and rotation"),
                        "0",
                        p,
                    )
                    .on_click(cx.listener(|s, _, _, cx| s.zoom(0., cx))),
                );
        }
        if self.can_output_image() {
            let busy = state.pending || self.copying;
            bar = bar
                .child(div().w(px(1.)).h(px(16.)).mx_1().bg(p.edge))
                .child(
                    tool(
                        "copy-picture",
                        if self.copied { "\u{e73e}" } else { "\u{e8c8}" },
                        t("复制图片", "Copy image"),
                        "Ctrl+C",
                        p,
                    )
                    .when(self.copied, |d| d.text_color(p.active))
                    .when(busy, |d| d.opacity(0.45))
                    .on_click(cx.listener(|s, _, _, cx| s.output_image(Output::Copy, cx))),
                )
                .child(
                    tool(
                        "save-picture",
                        "\u{e792}",
                        t("另存 PNG 副本", "Save PNG copy"),
                        "Ctrl+Shift+S",
                        p,
                    )
                    .when(busy, |d| d.opacity(0.45))
                    .on_click(cx.listener(|s, _, _, cx| s.output_image(Output::Save, cx))),
                );
        }
        if self.page.partial {
            bar = bar.child(div().flex_none().px_2().text_color(p.dim).child(
                if self.page.text.is_some() {
                    t("仅前 1 MiB", "First 1 MiB only")
                } else {
                    t("部分预览", "Partial preview")
                },
            ));
        }
        if has_text {
            bar = bar
                .child(
                    tool(
                        "find",
                        "\u{e721}",
                        if pdf {
                            t("在 PDF 中查找", "Find in PDF")
                        } else if self.page.slide_stamp.is_some() {
                            t("在此幻灯片中查找", "Find on this slide")
                        } else if sheet {
                            t("在此工作表中查找", "Find in this sheet")
                        } else {
                            t("查找", "Find")
                        },
                        "Ctrl+F",
                        p,
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.open_find(w, cx))),
                )
                .child(
                    tool(
                        "copy-text",
                        if self.copying {
                            "\u{e823}"
                        } else if self.copied {
                            "\u{e73e}"
                        } else {
                            "\u{e8c8}"
                        },
                        if pdf {
                            t("复制本页文字", "Copy page text")
                        } else if self.page.slide_stamp.is_some() {
                            t("复制幻灯片文字", "Copy slide text")
                        } else if sheet && self.grid.label().is_some() {
                            t("复制选中单元格", "Copy selected cells")
                        } else if sheet {
                            t("复制当前行段", "Copy current rows")
                        } else {
                            if self.page.text.is_some() && state.plain.line().is_some() {
                                t("复制选中行", "Copy selected lines")
                            } else {
                                t("复制文本", "Copy text")
                            }
                        },
                        "Ctrl+C",
                        p,
                    )
                    .when(self.copied, |d| d.text_color(p.active))
                    .when(self.copying || self.paging.pending.is_some(), |d| {
                        d.opacity(0.5)
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.copy_text(cx))),
                );
        }
        if self.editable() {
            bar = bar.child(
                tool(
                    "edit-text",
                    "\u{e70f}",
                    t("编辑文本", "Edit text"),
                    "Ctrl+E",
                    p,
                )
                .on_click(cx.listener(|s, _, w, cx| {
                    s.close_find(w, cx);
                    s.edit_text(w, cx)
                })),
            );
        }
        bar
    }
    fn drawing(&self, p: Palette, cx: &Context<Self>) -> Div {
        let state = self.full.as_ref().unwrap();
        let mut area = div()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .relative()
            .overflow_hidden()
            .bg(p.panel);
        if let Some(bitmap) = state.rotated.as_ref().or(self.page.image.as_ref()) {
            let (zoom, pan, viewport) = (state.zoom, state.pan, state.viewport.clone());
            let bitmap = bitmap.clone();
            area = area.child(
                div()
                    .id("picture-viewport")
                    .size_full()
                    .when(zoom > 1., |d| {
                        d.cursor(if state.grip.is_some() {
                            CursorStyle::ClosedHand
                        } else {
                            CursorStyle::OpenHand
                        })
                    })
                    .on_scroll(cx.listener(|s, ev: &ScrollEvent, _, cx| {
                        let delta = f32::from(ev.delta.pixel_delta(px(16.)).y);
                        if delta != 0. {
                            s.zoom_at((delta / 180.).clamp(-0.4, 0.4).exp(), Some(ev.position), cx);
                            cx.stop_propagation();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, ev: &MouseDownEvent, _, cx| {
                            if ev.click_count == 2 {
                                s.zoom_at(
                                    if s.full.as_ref().unwrap().zoom > 1. {
                                        1. / s.full.as_ref().unwrap().zoom
                                    } else {
                                        2.
                                    },
                                    Some(ev.position),
                                    cx,
                                );
                            } else if let Some(reader) = s.full.as_mut().filter(|r| r.zoom > 1.) {
                                reader.grip = Some(ev.position - reader.pan);
                                cx.notify();
                            }
                        }),
                    )
                    .on_mouse_move(cx.listener(|s, ev: &MouseMoveEvent, _, cx| {
                        let Some(reader) = s.full.as_mut() else {
                            return;
                        };
                        let Some(start) = reader.grip else { return };
                        if ev.pressed_button == Some(MouseButton::Left) {
                            if let Some(source) = reader.rotated.as_ref().or(s.page.image.as_ref())
                            {
                                let v = reader.viewport.get();
                                reader.pan =
                                    fitted(v, source.size(0), reader.zoom, ev.position - start)
                                        .center()
                                        - v.center();
                            }
                        } else {
                            reader.grip = None;
                        }
                        cx.notify();
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.full.as_mut().unwrap().grip = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            if s.full.as_mut().unwrap().grip.take().is_some() {
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, w, _| {
                                viewport.set(bounds);
                                let rect = fitted(bounds, bitmap.size(0), zoom, pan);
                                let _ = w.paint_image(
                                    bounds,
                                    rect,
                                    Default::default(),
                                    bitmap,
                                    0,
                                    false,
                                );
                            },
                        )
                        .size_full(),
                    ),
            );
        }
        area
    }
    fn text_view(&self, p: Palette, cx: &Context<Self>) -> Div {
        let state = self.full.as_ref().unwrap();
        let list = uniform_list(
            "preview-lines",
            self.page.lines.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, _| {
                let reader = s.full.as_ref().unwrap();
                range
                    .filter_map(|i| {
                        let line = s.page.lines.get(i)?;
                        let hit = reader.matches.binary_search(&i).ok();
                        let selected = hit == Some(reader.current);
                        let row = div().flex().h(px(26.)).items_center().px_3().gap_2().when(
                            hit.is_some(),
                            |d| {
                                d.bg(if selected { p.soft } else { p.over })
                                    .text_color(p.active)
                            },
                        );
                        Some(match line {
                            Line::Text(text, heading) => row.child(
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .when(*heading, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child(text.replace(['\n', '\r'], " ").replace('\t', "    ")),
                            ),
                            Line::Entry(name, folder) => row
                                .child(
                                    glyph(if *folder { "\u{e8b7}" } else { "\u{e7c3}" })
                                        .text_color(p.dim),
                                )
                                .child(div().flex_none().whitespace_nowrap().child(name.clone())),
                            Line::Cells(cells) => {
                                let mut r = row.gap_0().border_b_1().border_color(p.divider);
                                for (j, field) in cells.iter().enumerate() {
                                    let value = field.clone();
                                    r = r.child(
                                        div()
                                            .id(("cell", i * 64 + j))
                                            .flex_none()
                                            .w(px(146.))
                                            .border_r_1()
                                            .border_color(p.divider)
                                            .px_2()
                                            .truncate()
                                            .child(field.clone())
                                            .tooltip(move |w, cx| {
                                                Tooltip::new(value.clone()).build(w, cx)
                                            }),
                                    );
                                }
                                r
                            }
                        })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&state.lines)
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(Some(state.widest))
        .size_full();
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .relative()
            .py_2()
            .bg(p.bg)
            .child(list)
            .child(Scrollbar::vertical(&state.lines).viewport_from_layout())
            .child(Scrollbar::horizontal(&state.lines).viewport_from_layout())
    }
    fn metadata(&self, p: Palette) -> Div {
        let mut body = div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .min_h_0()
            .min_w_0()
            .p_4();
        let Some(row) = self.row.as_ref() else {
            return body;
        };
        let meta = self.meta.as_ref().unwrap_or(&Value::Null);
        let mut card = div()
            .max_w(px(440.))
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_3()
            .rounded_lg()
            .p_5()
            .bg(p.bg)
            .border_1()
            .border_color(p.divider)
            .child(
                glyph(if row.dir { "\u{e8b7}" } else { "\u{e7c3}" })
                    .text_size(px(38.))
                    .text_color(p.active),
            )
            .child(detail(
                Fact::Type,
                meta["typeName"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        if row.dir {
                            t("文件夹", "Folder").to_owned()
                        } else {
                            ext(&row.name).to_uppercase()
                        }
                    }),
                p,
            ));
        if !row.dir {
            card = card.child(detail(Fact::Size, size_label(row, meta), p));
        }
        let time = meta["modified"]
            .as_i64()
            .map(|ms| data::modified(Some(ms)))
            .unwrap_or_else(|| row.modified.text());
        if !time.is_empty() {
            card = card.child(detail(Fact::Modified, time, p));
        }
        if let Some(err) = &self.error {
            card = card.child(
                div()
                    .text_color(p.danger)
                    .line_clamp(3)
                    .child(limit(err, 216)),
            );
        } else if row.dir || self.page.text.is_some() {
            card = card.child(if row.dir {
                t("空文件夹", "Empty folder")
            } else {
                t("空文件", "Empty file")
            });
        } else {
            let help = if self.archive_hint
                && crate::archive::Format::of(Path::new(&row.path)).is_some()
            {
                t(
                    "返回文件列表，按 Enter 浏览压缩包。",
                    "Return to the file list and press Enter to browse the archive.",
                )
            } else {
                t(
                    "此格式仅显示文件信息。",
                    "Only file details are available for this format.",
                )
            };
            card = card.child(div().text_color(p.dim).child(help));
        }
        body = body.child(card);
        body
    }
    pub(super) fn render_full(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        self.reflow(w, cx);
        let p = Palette::new(self.dark);
        if let Some(player) = &self.player {
            return div().size_full().child(player.clone());
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(p.panel)
            .text_color(p.ink)
            .text_size(px(13.))
            .line_height(px(19.));
        if self.loading {
            return panel
                .items_center()
                .justify_center()
                .text_color(p.dim)
                .child(t("正在加载预览…", "Loading preview…"));
        }
        let state = self.full.as_ref().unwrap();
        if self.editing() {
            return panel.child(self.editor_view(p, cx));
        }
        if self.page.image.is_some()
            || self.page.has_lines()
            || self.page.grid.is_some()
            || self.page.total > 1
            || self.editable()
        {
            panel = panel.child(self.controls(p, cx));
            if self.jump.invalid {
                panel = panel.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_color(p.danger)
                        .text_size(px(12.))
                        .child(if self.page.grid.is_some() {
                            t("单元格不可用或已隐藏。", "Cell unavailable or hidden.")
                        } else if self.page.text.is_some() {
                            t("行号超出范围。", "Line number out of range.")
                        } else if self.page.slide_stamp.is_some() {
                            t("幻灯片编号超出范围。", "Slide number out of range.")
                        } else {
                            t("PDF 页码超出范围。", "PDF page out of range.")
                        }),
                );
            }
            if let Some(action) = state.output {
                panel = panel.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_size(px(12.))
                        .text_color(p.dim)
                        .child(if action == Output::Save {
                            t("正在保存…", "Saving…")
                        } else {
                            t("正在复制…", "Copying…")
                        }),
                );
            } else if let Some(saved) = state.saved_path.clone() {
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .text_size(px(12.))
                        .text_color(p.active)
                        .child(t("已保存", "Saved"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.ink)
                                .child(saved.clone()),
                        )
                        .child(
                            icon_button("copy-export-path", "\u{e71b}", p)
                                .tooltip(crate::native_picker::view::hint(
                                    t("复制路径", "Copy path"),
                                    "",
                                ))
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(saved.clone()))
                                }),
                        ),
                );
            }
            if let Some(error) = &self.copy_error {
                panel = panel.child(
                    div()
                        .text_color(p.danger)
                        .px_3()
                        .py_1()
                        .text_size(px(12.))
                        .child(error.clone()),
                );
            }
        }
        if !self.page.link.is_empty() && state.query.is_none() {
            return panel.child(
                div()
                    .id("full-link")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .w_full()
                            .justify_center()
                            .child(self.link_view(p, cx).max_w(px(780.))),
                    ),
            );
        }
        if let Some(input) = &state.query {
            let count = state.matches.len();
            let position = if count > 0 { state.current + 1 } else { 0 };
            panel = panel.child(
                div()
                    .h(px(44.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.divider)
                    .bg(p.group)
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(crate::native_picker::view::field(Input::new(input), p)),
                    )
                    .child(if state.plain.limited {
                        format!("{position} / {count}+")
                    } else {
                        format!("{position} / {count}")
                    })
                    .child(
                        tool(
                            "prev-hit",
                            "\u{e70e}",
                            t("上一处", "Previous match"),
                            "Shift+Enter / Shift+F3",
                            p,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.find_next(true, cx))),
                    )
                    .child(
                        tool(
                            "next-hit",
                            "\u{e70d}",
                            t("下一处", "Next match"),
                            "Enter / F3",
                            p,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.find_next(false, cx))),
                    )
                    .child(
                        tool(
                            "close-find",
                            "\u{e711}",
                            t("关闭查找", "Close find"),
                            "Esc",
                            p,
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.close_find(w, cx))),
                    ),
            );
        }
        if state.query.is_some()
            && let Some(summary) = self.pdf_context(state.current, p)
        {
            panel = panel.child(summary);
        }
        if let Some(doc) = &self.page.text
            && doc.len_lines() != 0
        {
            if let Some(error) = state.plain.error.clone() {
                panel = panel.child(div().px_3().py_1().text_color(p.danger).child(error));
            }
            return panel.child(self.plain_view(doc, p, cx));
        }
        if self.page.grid.is_some() {
            return panel.child(self.grid_view(p, cx));
        }
        if self.page.image.is_none() && !self.page.has_lines() {
            return panel.child(self.metadata(p));
        }
        panel.child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .when(self.page.image.is_some(), |d| d.child(self.drawing(p, cx)))
                .when(
                    self.page.has_lines()
                        && (self.page.slide_stamp.is_none()
                            || self.page.image.is_none()
                            || state.query.is_some()),
                    |d| d.child(self.text_view(p, cx)),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Page, json, rotate_pixels};
    #[test]
    fn rotation_fits_both_axes_and_panning_cannot_lose_the_image() {
        use gpui::{Bounds, DevicePixels, point, px, size};
        let v = Bounds::new(point(px(10.), px(90.)), size(px(1000.), px(500.)));
        for source in [
            size(DevicePixels(1450), DevicePixels(775)),
            size(DevicePixels(775), DevicePixels(1450)),
        ] {
            let fit = super::fitted(v, source, 1., point(px(-100.), px(350.)));
            assert!(fit.size.width <= v.size.width && fit.size.height <= v.size.height);
            assert_eq!(fit.center(), v.center());
            let moved = super::fitted(v, source, 3., point(px(10000.), px(-10000.)));
            assert!(moved.contains(&v.center()));
        }
    }
    #[test]
    fn rotated_previews_are_clockwise_with_source_unchanged() {
        let src = [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        ];
        let (result, w, h) = rotate_pixels(&src, 3, 2, 1).unwrap();
        assert_eq!((w, h), (2, 3));
        assert_eq!(&result[0..8], &[13, 14, 15, 16, 1, 2, 3, 4]);
        assert_eq!(rotate_pixels(&result, w, h, 3).unwrap().0, src);
        let (twice, w2, h2) = rotate_pixels(&result, w, h, 1).unwrap();
        assert_eq!((w2, h2), (3, 2));
        assert_eq!(rotate_pixels(&src, 3, 2, 2).unwrap().0, twice);
        assert_eq!(rotate_pixels(&twice, w2, h2, 2).unwrap().0, src);
        assert_eq!(&src[..4], &[1, 2, 3, 4]);
        assert!(rotate_pixels(&src, 3, 3, 1).is_none());
        assert!(rotate_pixels(&[], 60000, 60000, 2).is_none());
    }
    #[test]
    fn only_complete_versioned_text_can_enter_edit_mode() {
        let mut req = json!({"kind":"text","text":"example","canCopy":true,"editToken":"1".repeat(64),"truncated":false});
        assert!(Page::summarize_for(&req, true).edit_token.is_some());
        assert!(Page::summarize_for(&req, false).edit_token.is_none());
        req["canCopy"] = false.into();
        assert!(Page::summarize_for(&req, true).edit_token.is_none());
        req["canCopy"] = true.into();
        req["truncated"] = true.into();
        assert!(Page::summarize_for(&req, true).edit_token.is_none());
        req["truncated"] = false.into();
        req["editToken"] = "invalid".into();
        assert!(Page::summarize_for(&req, true).edit_token.is_none());
    }

    #[test]
    fn image_actions_need_the_exact_version_of_the_local_image() {
        let stamp = "2a".repeat(32);
        let mut input =
            serde_json::json!({"kind":"image","pictureStamp":stamp,"width":300,"height":200});
        assert!(
            super::Page::summarize_for(&input, false)
                .picture_stamp
                .is_none()
        );
        assert_eq!(
            super::Page::summarize_for(&input, true)
                .picture_stamp
                .as_deref(),
            Some(stamp.as_str())
        );
        input["kind"] = "pdf".into();
        assert!(
            super::Page::summarize_for(&input, true)
                .picture_stamp
                .is_none()
        );
        input["kind"] = "image".into();
        input["pictureStamp"] = "incomplete".into();
        assert!(
            super::Page::summarize_for(&input, true)
                .picture_stamp
                .is_none()
        );
    }
    #[test]
    fn full_text_preserves_original_line_endings_for_copy() {
        let text = "第一行\r\nsecond\tcolumn\r\n".repeat(300);
        let p = Page::summarize_for(&json!({"kind":"text","text":text}), true);
        assert_eq!(p.text.as_ref().unwrap().len_lines(), 600);
        assert_eq!(p.copy_string(), text);
        assert!(!p.partial);
    }
    #[test]
    fn full_zip_listing_is_bounded_and_uses_more_of_the_worker_response() {
        let v = json!({"kind":"archive","items":vec!["abc";240],"count":240});
        assert_eq!(Page::summarize(&v).lines.len(), 24);
        let p = Page::summarize_for(&v, true);
        assert_eq!(p.lines.len(), 240);
        assert!(!p.partial);
    }
}
