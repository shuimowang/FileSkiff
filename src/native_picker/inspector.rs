//! GPUI inspector with opt-in editing of versioned local text. The preview subprocess owns file parsing, including
//! WIC, PDF, ZIP and Open XML. The view retains only a small display model.
mod editor;
mod full;
mod links;
mod member;
mod navigation;
mod pdf;
mod plain;
mod sheet;
use super::media::{self, Player};
use member::MemberSource;

use super::{
    data::{self, Row},
    view::{Palette, action, bytes, glyph, icon_button},
};
use crate::{i18n::t, previews};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

const TEXT_CHARS: usize = 5000;
const MAX_LINES: usize = 65;
const MAX_ROWS: usize = 24;

pub(super) struct OpenFull;
impl EventEmitter<OpenFull> for Inspector {}
pub(super) struct LinkLocation {
    pub folder: String,
    pub target: Option<String>,
}
impl EventEmitter<LinkLocation> for Inspector {}

pub(super) struct Inspector {
    pub(super) archive_hint: bool,
    paging: navigation::Paging,
    jump: navigation::Jump,
    pdf: pdf::Document,
    grid: sheet::State,
    dark: bool,
    roots: Vec<String>,
    full: Option<full::Reader>,
    editor: Option<editor::Draft>,
    copying: bool,
    copy_error: Option<String>,
    player: Option<Entity<Player>>,
    member: Option<Arc<MemberSource>>,
    read_job: Option<Arc<crate::archive::Activity>>,
    autoplay: bool,
    levels: (f64, bool),
    row: Option<Row>,
    count: usize,
    epoch: Arc<AtomicU64>,
    meta: Option<Value>,
    folder_size: Option<super::folder_sizes::Reading>,
    page: Page,
    loading: bool,
    copied: bool,
    error: Option<String>,
    scroll: ScrollHandle,
}

#[derive(Default)]
struct Page {
    pdf_stamp: Option<String>,
    slide_stamp: Option<String>,
    link: Vec<links::LinkProperty>,
    locating: Option<usize>,
    link_copied: Option<usize>,
    link_error: Option<String>,
    image: Option<Arc<RenderImage>>,
    media_bytes: Option<Vec<u8>>,
    picture_stamp: Option<String>,
    image_size: Option<(u64, u64)>,
    badge: String,
    lines: Vec<Line>,
    partial: bool,
    current: usize,
    total: usize,
    sheet_stamp: Option<String>,
    grid: Option<sheet::Grid>,
    text: Option<plain::Document>,
    copy_source: bool,
    edit_token: Option<String>,
    search_rows: Arc<Vec<String>>,
}

enum Line {
    Text(String, bool),
    Entry(String, bool),
    Cells(Vec<String>),
}

fn limit(text: &str, cap: usize) -> String {
    match text.char_indices().nth(cap) {
        Some((n, _)) => format!("{}…", &text[..n]),
        None => text.to_owned(),
    }
}

fn size_label(row: &Row, meta: &Value) -> String {
    meta["size"]
        .as_u64()
        .or_else(|| row.size_known.then_some(row.bytes))
        .map(bytes)
        .unwrap_or_else(|| "—".into())
}

fn ext(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn can_read(row: &Row) -> bool {
    if row.dir {
        return true;
    }
    let suffix = ext(&row.name);
    // The regular player registers a streaming file handle. Do not open a
    // stream just to show metadata, or probe installers as archive files.
    if previews::media_mime(&suffix).is_some() {
        return false;
    }
    static FORMATS: OnceLock<Value> = OnceLock::new();
    let formats = FORMATS.get_or_init(previews::formats);
    suffix.is_empty()
        || suffix == "lnk"
        || values(&formats["common"]).any(|k| k.as_str() == Some(suffix.as_str()))
        || values(&formats["names"]).any(|k| {
            k.as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&row.name))
        })
}

fn values(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn png_preview(uri: &Value, renderer: SvgRenderer, expanded: bool) -> Option<Arc<RenderImage>> {
    // Only static, bounded PNGs already rasterized by the isolated worker.
    let encoded = uri.as_str()?.strip_prefix("data:image/png;base64,")?;
    if encoded.len()
        > if expanded {
            33 * 1024 * 1024
        } else {
            12 * 1024 * 1024
        }
    {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()));
        let info = decoder.read_header_info().ok()?;
        if info.width == 0
            || info.height == 0
            || info.width.max(info.height) > if expanded { 2400 } else { 2048 }
            || u64::from(info.width) * u64::from(info.height)
                > if expanded { 5_760_000 } else { 3_000_000 }
            || info.animation_control.is_some()
        {
            return None;
        }
    }
    Image::from_bytes(ImageFormat::Png, bytes)
        .to_image_data(renderer)
        .ok()
}

fn run_text(v: &Value, cap: usize) -> String {
    values(&v["runs"])
        .filter_map(|r| r["text"].as_str())
        .flat_map(str::chars)
        .take(cap)
        .collect()
}

impl Page {
    fn document(&mut self, v: &Value, expanded: bool, max_rows: usize) {
        let mut remaining = if expanded { 250_000 } else { TEXT_CHARS };
        for block in values(&v["entries"]).chain(values(&v["items"])) {
            if remaining == 0 || self.lines.len() >= max_rows {
                self.partial = true;
                break;
            }
            match block["kind"].as_str() {
                Some("table") => {
                    for row in values(&block["rows"]).take(max_rows - self.lines.len()) {
                        let cells = values(row)
                            .take(8)
                            .filter_map(Value::as_str)
                            .map(|s| limit(s, 100))
                            .collect::<Vec<_>>();
                        remaining = remaining.saturating_sub(cells.iter().map(String::len).sum());
                        self.lines.push(Line::Cells(cells));
                    }
                }
                Some("paragraph") | Some("shape") => {
                    let heading = block["level"].as_i64().unwrap_or(0) > 0;
                    for para in std::iter::once(block).chain(values(&block["paragraphs"])) {
                        if remaining == 0 || self.lines.len() >= max_rows {
                            self.partial = true;
                            break;
                        }
                        let text = run_text(para, if expanded { 4096 } else { 512 });
                        if text.trim().is_empty() {
                            continue;
                        }
                        let text = limit(&text, remaining);
                        remaining = remaining.saturating_sub(text.chars().count());
                        self.lines.push(Line::Text(text, heading));
                    }
                }
                _ => {}
            }
        }
    }

    #[cfg(test)]
    fn summarize(v: &Value) -> Self {
        Self::summarize_for(v, false)
    }
    fn summarize_for(v: &Value, expanded: bool) -> Self {
        let max_rows = if expanded { 4000 } else { MAX_ROWS };
        let mut page = Page {
            total: v["pageCount"].as_u64().unwrap_or(0) as usize,
            current: v["page"].as_u64().unwrap_or(0) as usize,
            partial: v["truncated"] == true || v["more"] == true,
            ..Self::default()
        };
        match v["kind"].as_str() {
            Some("pdf") => {
                page.badge = "PDF".into();
                page.pdf_stamp = v["pdfStamp"]
                    .as_str()
                    .filter(|v| {
                        v.len() == 64
                            && v.bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    })
                    .map(str::to_owned);
            }
            Some("text" | "web") => {
                let raw = v["text"].as_str().unwrap_or_default();
                page.badge = v["encoding"].as_str().unwrap_or_default().to_string();
                if expanded {
                    page.copy_source = v["canCopy"] == true;
                    if page.copy_source && v["truncated"] == false {
                        page.edit_token = v["editToken"]
                            .as_str()
                            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                            .map(str::to_owned);
                    }
                    page.text = Some(plain::Document::new(raw));
                    return page;
                }
                let excerpt = raw
                    .lines()
                    .take(MAX_LINES)
                    .map(|s| limit(s, 220))
                    .collect::<Vec<_>>()
                    .join("\n");
                page.partial |= raw.lines().nth(MAX_LINES).is_some()
                    || excerpt.chars().nth(TEXT_CHARS).is_some();
                let text = limit(&excerpt, TEXT_CHARS);
                if !text.is_empty() {
                    page.lines.push(Line::Text(text, false));
                }
            }
            Some("image") => {
                if expanded {
                    page.picture_stamp = v["pictureStamp"]
                        .as_str()
                        .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                        .map(str::to_owned);
                }
                if let (Some(w), Some(h)) = (v["width"].as_u64(), v["height"].as_u64()) {
                    page.image_size = Some((w, h));
                    page.badge = format!("{w} × {h}");
                }
            }
            Some("folder" | "archive") => {
                let n = v["count"]
                    .as_u64()
                    .unwrap_or_else(|| values(&v["items"]).count() as u64);
                let suffix = if v["kind"] == "folder" && v["more"] == true {
                    "+"
                } else {
                    ""
                };
                page.badge = format!("{n}{suffix} {}", t("项", "items"));
                page.partial |= n > max_rows as u64;
                for e in values(&v["items"]).take(max_rows) {
                    if let Some(name) = e.as_str().or_else(|| e["name"].as_str()) {
                        page.lines.push(Line::Entry(
                            limit(name, if expanded { 1024 } else { 220 }),
                            e["isDir"] == true || name.ends_with('/'),
                        ));
                    }
                }
            }
            Some("slides") => {
                page.badge = "PowerPoint".into();
                page.slide_stamp = v["officeStamp"]
                    .as_str()
                    .filter(|v| v.len() == 64 && v.bytes().all(|c| c.is_ascii_hexdigit()))
                    .map(str::to_owned);
                if expanded || !v["uri"].is_string() {
                    page.document(v, expanded, max_rows);
                }
            }
            Some("word") => page.document(v, expanded, max_rows),
            Some("sheet") => page.read_sheet(v, expanded),
            Some("shortcut") => {
                for kind in ["target", "working", "arguments", "description"] {
                    let Some(item) = values(&v["properties"])
                        .take(8)
                        .find(|entry| entry["kind"] == kind)
                    else {
                        continue;
                    };
                    if let Some(property) = links::LinkProperty::read(item) {
                        if expanded {
                            page.lines.push(Line::Text(
                                item["label"].as_str().unwrap_or_default().to_owned(),
                                true,
                            ));
                            page.lines.push(Line::Text(
                                item["text"].as_str().unwrap_or_default().to_owned(),
                                false,
                            ));
                        }
                        page.link.push(property);
                    }
                }
            }
            _ => {}
        }
        page
    }

    fn read(
        row: &Row,
        index: usize,
        stamp: Option<String>,
        renderer: SvgRenderer,
        expanded: bool,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self, String> {
        let (command, args) = if let Some(stamp) = stamp {
            if row.name.to_ascii_lowercase().ends_with(".pdf") {
                (
                    "pdf_page",
                    json!({"path":row.path,"page":index,"stamp":stamp,"edge":if expanded {1750} else {760}}),
                )
            } else {
                (
                    "sheet_page",
                    json!({"path":row.path,"sheet":index,"start":0,"stamp":stamp}),
                )
            }
        } else {
            (
                "preview",
                json!({"path":row.path,"isDir":row.dir,"page":index,"expanded":expanded}),
            )
        };
        let v = previews::worker::request(command, &args, stop)?;
        if stop() {
            return Err(String::new());
        }
        Self::from_payload(&v, renderer, expanded)
    }

    fn from_payload(v: &Value, renderer: SvgRenderer, expanded: bool) -> Result<Self, String> {
        let mut page = Self::summarize_for(v, expanded);
        if expanded && page.grid.is_none() && page.text.is_none() {
            page.search_rows = Arc::new(
                page.lines
                    .iter()
                    .map(|line| line.as_text().to_lowercase())
                    .collect(),
            );
        }
        page.image = match v["kind"].as_str() {
            Some("pdf" | "image" | "slides") => png_preview(&v["uri"], renderer, expanded),
            Some("word") => values(&v["entries"])
                .chain(values(&v["items"]))
                .find(|item| item["kind"] == "image")
                .and_then(|item| {
                    png_preview(
                        if item["src"].is_string() {
                            &item["src"]
                        } else {
                            &item["uri"]
                        },
                        renderer,
                        expanded,
                    )
                }),
            _ => None,
        };
        Ok(page)
    }
}

impl Drop for Inspector {
    fn drop(&mut self) {
        if let Some(job) = self.read_job.take() {
            job.cancel();
        }
        self.epoch.fetch_add(1, Ordering::Relaxed);
    }
}

impl Inspector {
    pub(super) fn new(dark: bool, roots: Vec<String>, _: &mut Context<Self>) -> Self {
        Self {
            paging: Default::default(),
            archive_hint: false,
            jump: Default::default(),
            pdf: Default::default(),
            grid: Default::default(),
            dark,
            roots,
            full: None,
            editor: None,
            copying: false,
            copy_error: None,
            player: None,
            member: None,
            read_job: None,
            autoplay: false,
            levels: (0.65, false),
            row: None,
            count: 0,
            epoch: Arc::new(AtomicU64::new(0)),
            meta: None,
            folder_size: None,
            page: Page::default(),
            loading: false,
            copied: false,
            error: None,
            scroll: ScrollHandle::new(),
        }
    }
    pub(super) fn preview_result(&self, path: &str) -> Option<bool> {
        let row = self.row.as_ref();
        if row.is_none_or(|r| {
            crate::files::path_key(Path::new(&r.path)) != crate::files::path_key(Path::new(path))
        }) {
            return Some(false);
        }
        if self.loading {
            return None;
        }
        Some(self.error.is_none() && (self.player.is_some() || row.is_some_and(can_read)))
    }
    pub(super) fn handoff(&mut self, row: &Row, cx: &mut Context<Self>) -> Option<Entity<Player>> {
        if self.row.as_ref() != Some(row) {
            return None;
        }
        let player = self.player.take()?;
        self.levels = player.read(cx).levels();
        player.update(cx, |p, cx| p.layout(false, self.dark, cx));
        cx.notify();
        Some(player)
    }
    pub(super) fn begin_full(
        &mut self,
        row: Row,
        present: Option<Entity<Player>>,
        autoplay: bool,
        cx: &mut Context<Self>,
    ) {
        self.autoplay = autoplay;
        self.player = present;
        self.show(Some(row), 1, cx);
    }
    pub(super) fn has_media(&self) -> bool {
        self.player.is_some()
    }
    pub(super) fn media_key(&self, e: &KeyDownEvent, cx: &mut App) -> bool {
        self.player
            .as_ref()
            .is_some_and(|p| p.update(cx, |p, cx| p.key(e, cx)))
    }
    pub(super) fn pause_media(&self, cx: &mut Context<Self>) {
        if let Some(p) = &self.player {
            p.update(cx, |p, cx| p.pause(cx));
        }
    }
    fn play(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.row.as_ref().filter(|r| !r.dir) else {
            return;
        };
        let Some(video) = media::kind(&row.path) else {
            return;
        };
        let input = if self.member.is_some() {
            let Some(bytes) = self.page.media_bytes.take() else {
                return;
            };
            media::Source::Member(row.name.clone(), Arc::new(bytes))
        } else {
            media::Source::File(row.path.clone())
        };
        let small = self.full.is_none();
        self.player = Some(cx.new(|cx| {
            Player::new(
                input,
                video,
                self.dark,
                small,
                small || self.autoplay,
                self.levels,
                cx,
            )
        }));
        cx.notify();
    }
    pub(super) fn show_folder_size(
        &mut self,
        reading: Option<super::folder_sizes::Reading>,
        cx: &mut Context<Self>,
    ) {
        if self.folder_size != reading {
            self.folder_size = reading;
            cx.notify();
        }
    }
    // A content notification or F5 can invalidate the selected item even
    // when the writer kept both the original size and modification time.
    // Do not reset an active editor, playback session or archive member.
    pub(super) fn reread(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.editor.is_some()
            || self.player.is_some()
            || self.member.is_some()
            || self.full.is_some()
            || self.row.as_ref().is_none_or(|r| r.path != path)
        {
            return;
        }
        self.meta = None;
        self.fetch(0, None, cx);
    }
    pub(super) fn show(&mut self, row: Option<Row>, count: usize, cx: &mut Context<Self>) {
        self.show_selection(row, count, false, cx)
    }
    pub(super) fn show_selection(
        &mut self,
        row: Option<Row>,
        count: usize,
        explicit: bool,
        cx: &mut Context<Self>,
    ) {
        if self.editor.is_some() {
            return;
        }
        let row = row.filter(|_| count == 1);
        if self.count == count
            && match (&self.row, &row) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    a.path == b.path
                        && a.modified == b.modified
                        && a.bytes == b.bytes
                        && a.size_known == b.size_known
                        && a.dir == b.dir
                }
                _ => false,
            }
        {
            return;
        }
        if self.row.is_some()
            && let Some(previous) = self.player.take()
        {
            self.levels = previous.read(cx).levels();
        }
        self.count = count;
        self.row = row;
        self.meta = None;
        self.copied = false;
        self.load_page(0, None, explicit, cx);
        if self.full.is_some() && self.player.is_none() {
            self.play(cx);
        }
    }
    fn fetch(&mut self, index: usize, stamp: Option<String>, cx: &mut Context<Self>) {
        self.load_page(index, stamp, false, cx);
    }
    fn load_page(
        &mut self,
        index: usize,
        stamp: Option<String>,
        explicit: bool,
        cx: &mut Context<Self>,
    ) {
        self.grid = Default::default();
        self.pdf = Default::default();
        self.jump = Default::default();
        self.paging = Default::default();
        let epoch = self.epoch.clone();
        let ticket = epoch.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        self.reset_full(cx);
        self.copying = false;
        self.copy_error = None;
        self.copied = false;
        self.error = None;
        self.loading = false;
        if let Some(image) = self.page.image.take() {
            cx.drop_image(image, None);
        }
        self.page = Page::default();
        if let Some(job) = self.read_job.take() {
            job.cancel();
        }
        self.scroll = ScrollHandle::new();
        cx.notify();
        let Some(row) = self.row.clone() else {
            return;
        };
        let initial = self.meta.is_none() && self.member.is_none();
        if initial {
            // A disconnected drive may block a metadata query. Keep at most
            // two outstanding calls and always show the cached row immediately.
            static SLOTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let path = row.path.clone();
            let live = epoch.clone();
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(115))
                    .await;
                if live.load(Ordering::Relaxed) != ticket
                    || SLOTS
                        .try_update(Ordering::AcqRel, Ordering::Acquire, |v| {
                            (v < 2).then_some(v + 1)
                        })
                        .is_err()
                {
                    return;
                }
                let meta = cx
                    .background_spawn(async move {
                        let v = crate::preview_meta::details(&json!({"path":path})).ok();
                        SLOTS.fetch_sub(1, Ordering::Release);
                        v
                    })
                    .await;
                let _ = this.update(cx, |s, cx| {
                    if s.epoch.load(Ordering::Relaxed) == ticket {
                        s.meta = meta;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if self.member.is_none() && !can_read(&row) {
            return;
        }
        self.loading = true;
        let renderer = cx.svg_renderer();
        let expanded = self.full.is_some();
        let member = self.member.clone().map(|source| {
            let job = Arc::new(crate::archive::Activity::default());
            self.read_job = Some(job.clone());
            (source, job)
        });
        cx.spawn(async move |this, cx| {
            // Keep rapid selections coalesced. Avoid probing even mapped drives
            // synchronously on the event thread.
            let immediate = if explicit && initial && !expanded && !row.dir {
                let path = row.path.clone();
                cx.background_spawn(async move { crate::files::identity::local(Path::new(&path)) })
                    .await
            } else {
                false
            };
            cx.background_executor()
                .timer(Duration::from_millis(if expanded || immediate {
                    40
                } else if initial {
                    135
                } else {
                    30
                }))
                .await;
            if epoch.load(Ordering::Relaxed) != ticket {
                return;
            }
            let result = cx
                .background_spawn(async move {
                    if let Some((member, job)) = member {
                        return member.read(index, stamp, renderer, job);
                    }
                    Page::read(&row, index, stamp, renderer, expanded, &|| {
                        epoch.load(Ordering::Relaxed) != ticket
                    })
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.epoch.load(Ordering::Relaxed) != ticket {
                    return;
                }
                s.loading = false;
                s.read_job = None;
                match result {
                    Ok(page) => {
                        if let Some(reader) = &mut s.full {
                            reader.widest = page.widest();
                        }
                        s.page = page;
                        if s.member.is_some() && s.page.media_bytes.is_some() {
                            s.play(cx);
                        }
                    }
                    Err(error) => s.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Clone, Copy)]
enum Fact {
    Type,
    Size,
    Created,
    Modified,
    Location,
}

fn detail(fact: Fact, text: String, p: Palette) -> Div {
    let (icon, title) = match fact {
        Fact::Type => ("\u{e8a5}", t("类型", "Type")),
        Fact::Size => ("\u{e9d9}", t("大小", "Size")),
        Fact::Created => ("\u{e787}", t("创建时间", "Created")),
        Fact::Modified => ("\u{e823}", t("修改时间", "Modified")),
        Fact::Location => ("\u{e8b7}", t("所在位置", "Location")),
    };
    div()
        .flex()
        .gap_2()
        .w_full()
        .min_w_0()
        .text_size(px(12.))
        .line_height(px(18.))
        .child(
            div()
                .w(px(82.))
                .flex_none()
                .flex()
                .gap_1p5()
                .items_center()
                .text_color(p.dim)
                .child(glyph(icon).text_size(px(12.)).text_color(p.subtle))
                .child(title),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .when(matches!(fact, Fact::Location), |v| v.text_ellipsis_middle())
                .child(text.clone())
                .id(("preview-detail", fact as usize))
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(text.clone()).build(w, cx)
                }),
        )
}

fn entry(name: &str, folder: bool, p: Palette) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(25.))
        .w_full()
        .min_w_0()
        .child(
            glyph(if folder { "\u{e8b7}" } else { "\u{e7c3}" })
                .text_size(px(13.))
                .text_color(if folder { rgb(0xd39b38).into() } else { p.dim }),
        )
        .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
}

impl Inspector {
    fn card(&self, p: Palette) -> Div {
        let page = &self.page;
        // A photo already has a visual boundary. Keep the full width for
        // pixels and reserve the inset surface for text and folder contents.
        let mut card = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .w_full()
            .overflow_hidden()
            .rounded_lg()
            .text_size(px(13.))
            .line_height(px(19.))
            .when(page.image.is_none(), |d| d.p_3().bg(p.group));
        if self.loading {
            return card
                .py_6()
                .items_center()
                .text_color(p.dim)
                .child(t("正在加载预览…", "Loading preview…"));
        }
        if let Some(img_data) = &page.image {
            let size = img_data.size(0);
            let ratio = size.width.0.max(1) as f32 / size.height.0.max(1) as f32;
            card = card.child(
                div()
                    .w_full()
                    .min_h(px(86.))
                    .max_h(px(330.))
                    .aspect_ratio(ratio)
                    .relative()
                    .flex_none()
                    .child(
                        img(img_data.clone())
                            .absolute()
                            .inset_0()
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }
        for line in &page.lines {
            card = match line {
                Line::Text(text, heading) => card.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .overflow_hidden()
                        .flex_none()
                        .line_height(px(20.))
                        .when(*heading, |d| d.font_weight(FontWeight::SEMIBOLD))
                        .child(text.clone()),
                ),
                Line::Entry(name, folder) => card.child(entry(name, *folder, p)),
                Line::Cells(cells) => {
                    let mut row = div()
                        .w_full()
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(24.))
                        .text_size(px(12.))
                        .border_b_1()
                        .border_color(p.divider);
                    for cell in cells.iter().take(4) {
                        row = row.child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .px_1()
                                .child(cell.clone()),
                        );
                    }
                    card.child(row)
                }
            };
        }
        if page.image.is_none() && page.lines.is_empty() {
            let folder = self.row.as_ref().is_some_and(|r| r.dir);
            let empty = folder && !self.loading && self.error.is_none() && !page.badge.is_empty();
            card = card
                .items_center()
                .py_5()
                .gap_2()
                .text_color(p.dim)
                .child(
                    glyph(if folder { "\u{e8b7}" } else { "\u{e7c3}" })
                        .text_size(px(32.))
                        .text_color(p.subtle),
                )
                .child(if empty {
                    t("空文件夹", "Empty folder")
                } else {
                    t("文件信息", "File information")
                });
        }
        if page.partial {
            card = card.child(
                div()
                    .mt_1()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(t("部分预览", "Partial preview")),
            );
        }
        card
    }

    fn page_buttons(&self, p: Palette, cx: &Context<Self>) -> Div {
        let n = self.paging.pending.unwrap_or(self.page.current);
        let total = self.page.total;
        let mut nav = div()
            .flex()
            .flex_none()
            .w_full()
            .items_center()
            .gap_1()
            .text_color(p.dim)
            .text_size(px(12.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .flex_1()
                    .child(self.visible_badge()),
            );
        if let Some(doc) = self.page.text.as_ref().filter(|d| d.len_lines() > 0) {
            nav = nav.child(self.plain_locator(doc, p, cx));
        }
        if total > 1 {
            nav = nav
                .child(
                    icon_button("prev-page", "\u{e76b}", p)
                        .tooltip(crate::native_picker::view::hint_in(
                            crate::native_picker::keys::Scope::Preview,
                            if self.page.sheet_stamp.is_some() {
                                t("上一张工作表", "Previous sheet")
                            } else if self.page.slide_stamp.is_some() {
                                t("上一张幻灯片", "Previous slide")
                            } else {
                                t("上一页", "Previous page")
                            },
                            if self.full.is_some() { "PageUp" } else { "" },
                        ))
                        .when(n == 0, |d| d.opacity(0.35))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if s.page.total > 1 {
                                s.page_by(false, cx)
                            }
                        })),
                )
                .child(self.page_number(n, total, p, cx))
                .child(
                    icon_button("next-page", "\u{e76c}", p)
                        .tooltip(crate::native_picker::view::hint_in(
                            crate::native_picker::keys::Scope::Preview,
                            if self.page.sheet_stamp.is_some() {
                                t("下一张工作表", "Next sheet")
                            } else if self.page.slide_stamp.is_some() {
                                t("下一张幻灯片", "Next slide")
                            } else {
                                t("下一页", "Next page")
                            },
                            if self.full.is_some() { "PageDown" } else { "" },
                        ))
                        .when(n + 1 >= total, |d| d.opacity(0.35))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if s.page.total > 1 {
                                s.page_by(true, cx)
                            }
                        })),
                );
        }
        nav
    }
}

impl Render for Inspector {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.full.is_some() {
            return self.render_full(w, cx);
        }
        let p = Palette::new(self.dark);
        let header = div()
            .flex()
            .h(px(30.))
            .flex_none()
            .items_center()
            .pl_4()
            .pr_2()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .text_size(px(12.))
            .text_color(p.dim)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(t("文件预览", "File preview")),
            )
            .when(self.row.is_some(), |d| {
                let caption = if self.copied {
                    t("已复制", "Copied")
                } else {
                    t("复制路径", "Copy path")
                };
                d.child(
                    div()
                        .id("copy-selected-path")
                        .h(px(26.))
                        .flex_none()
                        .flex()
                        .gap_1p5()
                        .px_2()
                        .rounded_md()
                        .items_center()
                        .cursor_pointer()
                        .when(self.copied, |d| d.text_color(p.active))
                        .hover(move |d| d.bg(p.over).text_color(p.active))
                        .child(
                            glyph(if self.copied { "\u{e73e}" } else { "\u{e8c8}" })
                                .text_size(px(13.)),
                        )
                        .child(caption)
                        .tooltip(crate::native_picker::view::hint(
                            t("复制路径", "Copy path"),
                            "Ctrl+Shift+C",
                        ))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(row) = &s.row {
                                cx.write_to_clipboard(ClipboardItem::new_string(row.path.clone()));
                                s.copied = true;
                                cx.notify();
                            }
                        })),
                )
            });
        let pane = div()
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(13.))
            .line_height(px(19.))
            .flex()
            .flex_col()
            .child(header);
        let Some(row) = &self.row else {
            let n = self.count;
            let hint = if n > 1 {
                crate::i18n::fmt!("已选择 {n} 项","Selected {n}";n)
            } else {
                t("选择一个项目以预览。", "Select an item to preview.").to_owned()
            };
            return pane.child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .px_5()
                    .justify_center()
                    .items_center()
                    .gap_3()
                    .text_color(p.dim)
                    .text_center()
                    .child(glyph("\u{e8a5}").text_size(px(28.)).text_color(p.subtle))
                    .child(hint),
            );
        };
        let identity = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .child(
                div()
                    .id("preview-filename")
                    .w_full()
                    .flex_none()
                    .overflow_hidden()
                    .line_clamp(3)
                    .text_size(px(15.))
                    .line_height(px(21.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(row.name.clone())
                    .tooltip(crate::native_picker::view::hint(row.name.clone(), "")),
            )
            .when(self.page.total > 1 || !self.page.badge.is_empty(), |d| {
                d.child(self.page_buttons(p, cx))
            });
        let mut content = div()
            .id("inspector-content")
            .flex()
            .flex_col()
            .gap_3()
            .flex_1()
            .min_h_0()
            .p_4()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(identity);
        content = if !self.page.link.is_empty() {
            content.child(self.link_view(p, cx))
        } else if let Some(player) = &self.player {
            content.child(div().h(px(207.)).w_full().flex_none().child(player.clone()))
        } else if !row.dir
            && let Some(video) = media::kind(&row.path)
        {
            content.child(
                div()
                    .id("inline-player")
                    .flex_none()
                    .flex()
                    .flex_col()
                    .h(px(124.))
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .rounded_lg()
                    .bg(p.soft)
                    .text_color(p.active)
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.over))
                    .child(glyph("\u{e768}").text_size(px(24.)))
                    .child(if video {
                        t("在此播放视频", "Play video here")
                    } else {
                        t("在此播放音频", "Play audio here")
                    })
                    .on_click(cx.listener(|s, _, _, cx| s.play(cx))),
            )
        } else {
            content.child(self.card(p))
        };
        if let Some(err) = &self.error {
            content = content.child(
                div()
                    .flex_none()
                    .text_color(p.danger)
                    .line_height(px(18.))
                    .child(limit(err, 230)),
            );
        }
        let meta = self.meta.as_ref().unwrap_or(&Value::Null);
        let fallback = if row.dir {
            t("文件夹", "Folder").to_string()
        } else {
            let suffix = ext(&row.name);
            if suffix.is_empty() {
                t("文件", "File").to_owned()
            } else {
                suffix.to_uppercase()
            }
        };
        // Shell metadata follows Windows, even when FileSkiff uses a
        // different language. Prefer the localized row type in that case.
        let kind = if crate::i18n::matches_windows() {
            meta["typeName"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or(fallback)
        } else {
            super::view::type_name(row)
        };
        let mut facts = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_none()
            .w_full()
            .pt_3()
            .border_t_1()
            .border_color(p.divider)
            .child(detail(Fact::Type, kind, p));
        if !row.dir {
            facts = facts.child(detail(Fact::Size, size_label(row, meta), p));
        } else if let Some(size) = self.folder_size {
            facts = facts.child(detail(Fact::Size, size.label(), p)).child(
                div()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(size.note(cx)),
            );
        }
        let created = data::modified(meta["created"].as_i64());
        let modified = if meta["modified"].is_i64() {
            data::modified(meta["modified"].as_i64())
        } else {
            row.modified.text()
        };
        if !created.is_empty() {
            facts = facts.child(detail(Fact::Created, created, p));
        }
        if !modified.is_empty() {
            facts = facts.child(detail(Fact::Modified, modified, p));
        }
        if let Some(dir) = Path::new(&row.path).parent() {
            facts = facts.child(detail(
                Fact::Location,
                dir.to_string_lossy().into_owned(),
                p,
            ));
        }
        let key = crate::native_picker::keys::caption(
            cx,
            crate::native_picker::keys::Scope::Main,
            t("空格", "Space"),
        );
        let bar = div().flex().flex_none().px_4().py_3().child(
            div()
                .id("quick-look")
                .flex()
                .w_full()
                .items_center()
                .justify_center()
                .gap_2()
                .h(px(32.))
                .rounded_md()
                .bg(p.soft)
                .text_color(p.active)
                .cursor_pointer()
                .hover(move |d| d.bg(p.over).text_color(p.ink))
                .child(glyph("\u{e740}").text_size(px(13.)))
                .child(t("完整预览", "Quick Look"))
                .when(!key.is_empty() && key.chars().count() <= 12, |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .px_1p5()
                            .rounded_sm()
                            .bg(p.bg)
                            .text_color(p.dim)
                            .child(key),
                    )
                })
                .tooltip(crate::native_picker::view::hint(
                    t("完整预览", "Quick Look"),
                    t("空格", "Space"),
                ))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenFull))),
        );
        pane.child(content.child(facts)).child(bar)
    }
}

#[cfg(test)]
mod tests {
    use super::{Line, MAX_ROWS, Page, TEXT_CHARS, json, limit};

    #[test]
    fn office_summary_preserves_paragraphs_and_tables() {
        let page = Page::summarize(&json!({"kind":"word","entries":[
            {"kind":"paragraph","level":2,"runs":[{"text":"青"},{"text":"屿"}]},
            {"kind":"table","rows":[["A","B"]]}
        ]}));
        assert!(matches!(&page.lines[0],Line::Text(text,true) if text=="青屿"));
        assert!(matches!(&page.lines[1],Line::Cells(row) if row==&["A","B"]));
        let page = Page::summarize(&json!({"kind":"slides","items":[
            {"kind":"shape","paragraphs":[{"runs":[{"text":"Slide"}]}]}
        ],"page":1,"pageCount":2}));
        assert_eq!((page.current, page.total), (1, 2));
        assert!(matches!(&page.lines[0],Line::Text(text,_) if text=="Slide"));
    }
    #[test]
    fn sparse_cells_keep_their_columns() {
        let page = Page::summarize(&json!({"kind":"sheet","entries":[
            {"row":0,"cells":[{"col":2,"text":"C1"}]},{"row":1,"cells":[{"col":0,"text":"A2"}]}
        ],"columns":3,"rowCount":2,"start":0,"end":2,"sheet":0,"sheets":["Sheet 1"]}));
        assert!(matches!(&page.lines[0],Line::Cells(row) if row==&["","","C1"]));
        assert!(matches!(&page.lines[1],Line::Cells(row) if row==&["A2","",""]));
    }
    #[test]
    fn previews_have_display_limits_and_never_parse_html() {
        let page =
            Page::summarize(&json!({"kind":"web","text":"<script>unsafe</script>\n".repeat(5000)}));
        assert!(page.partial);
        assert!(
            matches!(&page.lines[0],Line::Text(text,_) if text.contains("<script>") && text.len()<=TEXT_CHARS+3)
        );
        let page = Page::summarize(&json!({"kind":"archive","items":vec!["a";500],"count":500}));
        assert!(page.partial);
        assert_eq!(page.lines.len(), MAX_ROWS);
        assert_eq!(limit("a🍒b", 2), "a🍒…");
    }
}
