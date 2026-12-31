//! Native desktop folder window. All geometry is in physical client pixels.
//! Drawing and hit testing share the same clipped rectangles. No wallpaper
//! pixels or application content are sampled to compose an overlay.
use super::{Hit, Rect};
use crate::{
    desktop_canvas::native::{Bitmap, Painter},
    i18n::t,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
mod collections;
mod time_cards;
mod weather;
pub(super) use collections::{collection_order, render_collection};
pub(super) use time_cards::{parse_deadline, render_time, tick_key};
pub(super) use weather::render_weather;

pub(super) const MINT: u32 = 0xff75e4c7;
pub(super) const INK: u32 = 0xfff9fbff;
pub(super) const SUB: u32 = 0xffcddae5;
pub(super) const HAIRLINE: u32 = 0x35ffffff;
pub(super) const DEEP: u32 = 0x00101722;
pub(super) const HOVER: u32 = 0x21eef8ff;
pub(super) const SELECT: u32 = 0x3874e8c8;
const SEL_EDGE: u32 = 0xa68bead3;
const DROP: u32 = 0x7744b594;

pub(super) const DEFAULT_BACKGROUND_OPACITY: f64 = 0.40;

pub(super) fn background_opacity(spec: &Value) -> f64 {
    spec["opacity"]
        .as_f64()
        .unwrap_or(DEFAULT_BACKGROUND_OPACITY)
}

pub(super) struct Output {
    pub(super) bitmap: Bitmap,
    pub(super) hits: Vec<(Rect, Hit)>,
    pub(super) max_scroll: i32,
    pub(super) visible: Vec<String>,
    pub(super) resolved: usize,
}

fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect { x, y, w, h }
}
fn clip(r: Rect, c: Rect) -> Option<Rect> {
    let x = r.x.max(c.x);
    let y = r.y.max(c.y);
    let w = (r.x + r.w).min(c.x + c.w) - x;
    let h = (r.y + r.h).min(c.y + c.h) - y;
    (w > 0 && h > 0).then_some(rect(x, y, w, h))
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn items(g: &Value) -> &[Value] {
    g["items"].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn title(g: &Value) -> &str {
    let s = text(g, "title");
    if s.is_empty() { text(g, "name") } else { s }
}
fn alpha(f: f64) -> u32 {
    ((f.clamp(0., 1.) * 255.).round() as u32) << 24
}
fn subfolder(g: &Value) -> bool {
    !text(g, "path").is_empty() && !text(g, "path").eq_ignore_ascii_case(text(g, "root"))
}

// Search hits often have the same filename and a long shared path prefix.
// Preserve the nearest parent and, when possible, the drive as well.
fn location(path: &str, fits: impl Fn(&str) -> bool) -> String {
    if path.len() <= 512 && fits(path) {
        return path.into();
    }
    let drive = path.split_once('\\').map_or("", |p| p.0);
    let prefix = if drive.len() == 2 {
        format!("{drive}\\…\\")
    } else {
        "…\\".into()
    };
    let mut tail = String::new();
    for part in path.rsplit('\\').take(24) {
        if part.is_empty() || part == drive || part.len() > 510 {
            break;
        }
        let next = if tail.is_empty() {
            part.to_owned()
        } else {
            format!("{part}\\{tail}")
        };
        if next.len() > 512 || !fits(&format!("{prefix}{next}")) {
            break;
        }
        tail = next;
    }
    if !tail.is_empty() {
        return format!("{prefix}{tail}");
    }
    let last = path.rsplit('\\').next().unwrap_or(path);
    let mut result = "…".to_owned();
    for ch in last.chars().rev().take(76) {
        let mut next = result.clone();
        next.insert('…'.len_utf8(), ch);
        if !fits(&next) {
            break;
        }
        result = next;
    }
    result
}

#[derive(Clone, Copy)]
struct Dpi(f32);
impl Dpi {
    fn px(self, n: i32) -> i32 {
        (n as f32 * self.0).round() as i32
    }
}

#[derive(Clone, Copy)]
struct Grid {
    cols: i32,
    area: i32,
    gap: i32,
    row: i32,
    edge: i32,
    list: bool,
}
impl Grid {
    fn new(d: Dpi, area: i32, density: &str, mode: &str) -> Self {
        let (gap, large, small, icon, row) = match density {
            "compact" => (2, 80, 67, 44, 31),
            "comfortable" => (8, 106, 86, 58, 44),
            _ => (4, 94, 76, 50, 36),
        };
        let list = mode == "list";
        let big = mode == "large";
        let gap = d.px(if list { 2 } else { gap });
        let edge = d.px(if list {
            22
        } else if big {
            icon
        } else {
            35
        });
        let cols = if list {
            1
        } else {
            ((area + gap) / (d.px(if big { large } else { small }) + gap)).max(1)
        };
        let row = if list { d.px(row) } else { edge + d.px(38) };
        Self {
            cols,
            area,
            gap,
            row,
            edge,
            list,
        }
    }
    fn pitch(self) -> i32 {
        self.row + self.gap
    }
    fn rows(self, len: usize) -> i32 {
        len.div_ceil(self.cols as usize).min(i32::MAX as usize) as i32
    }
    fn height(self, len: usize) -> i32 {
        self.rows(len)
            .saturating_mul(self.pitch())
            .saturating_sub(self.gap)
            .max(0)
    }
    // Compute both edges independently so fractional DPI and odd widths
    // don't accumulate rounding error and send the final tile offscreen.
    fn cell(self, left: i32, y: i32, col: i32) -> Rect {
        let edge = |i: i32| ((i as i64 * (self.area + self.gap) as i64) / self.cols as i64) as i32;
        rect(
            left + edge(col),
            y,
            edge(col + 1) - edge(col) - self.gap,
            self.row,
        )
    }
    fn range(self, len: usize, y: i32, view: Rect) -> std::ops::Range<i32> {
        let rows = self.rows(len);
        let start = (view.y - y).div_euclid(self.pitch()).clamp(0, rows);
        let end = ((view.y + view.h - 1 - y).div_euclid(self.pitch()) + 1).clamp(0, rows);
        start..end
    }
}

struct Section<'a> {
    group: &'a Value,
    matches: Option<Vec<usize>>,
    offset: i32,
    head: i32,
    grid: Grid,
}
impl<'a> Section<'a> {
    fn len(&self) -> usize {
        self.matches
            .as_ref()
            .map_or_else(|| items(self.group).len(), Vec::len)
    }
    fn item(&self, n: usize) -> Option<&'a Value> {
        let i = match &self.matches {
            Some(v) => *v.get(n)?,
            None => n,
        };
        items(self.group).get(i)
    }
}
fn filtered(group: &Value, words: &[&str]) -> Vec<usize> {
    let group_name = title(group).to_lowercase();
    let needles: Vec<_> = words
        .iter()
        .copied()
        .filter(|word| !group_name.contains(word))
        .collect();
    items(group)
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            if needles.is_empty() {
                return Some(index);
            }
            let name = text(item, "name").to_lowercase();
            if needles.iter().all(|word| name.contains(word)) {
                return Some(index);
            }
            let path = text(item, "path").to_lowercase();
            let title = title(item).to_lowercase();
            needles
                .iter()
                .all(|word| name.contains(word) || path.contains(word) || title.contains(word))
                .then_some(index)
        })
        .collect()
}

fn group_grid(spec: &Value, group: &Value, d: Dpi, area: i32) -> Grid {
    let mode = spec["view"]
        .as_str()
        .or_else(|| group["view"].as_str())
        .unwrap_or("large");
    let mut grid = Grid::new(d, area, text(spec, "density"), mode);
    if grid.list && group["kind"] == "search" {
        grid.row += d.px(13);
    }
    grid
}

// Measure all tabs once on entry, before the first frame. Filtering, a tab
// change or an incoming file must never move a tile under the pointer.
pub(super) fn visit_height(spec: &Value, groups: &[&Value], scale: f32, width: i32) -> i32 {
    let d = Dpi(scale);
    if groups.is_empty() {
        return d.px(138);
    }
    let metrics = frame(groups, "", "", d, rect(0, 0, width, 1));
    let body = groups
        .iter()
        .map(|g| {
            let grid = group_grid(spec, g, d, metrics.area.w);
            let height = grid.height(items(g).len());
            if subfolder(g) {
                height.saturating_add(d.px(30))
            } else {
                height
            }
        })
        .max()
        .unwrap_or(0)
        .max(d.px(104));
    (metrics.area.y + d.px(8) + d.px(11) + d.px(1) + d.px(34)).saturating_add(body)
}

fn sections<'a>(
    spec: &Value,
    groups: &[&'a Value],
    active: usize,
    query: &str,
    d: Dpi,
    area: i32,
) -> (Vec<Section<'a>>, i32) {
    let search = query.to_lowercase();
    let words: Vec<_> = search.split_whitespace().collect();
    let mut sections = Vec::new();
    let mut offset = d.px(8);
    for (index, &group) in groups.iter().enumerate() {
        if words.is_empty() && index != active {
            continue;
        }
        let matches = (!words.is_empty()).then(|| filtered(group, &words));
        if matches.as_ref().is_some_and(Vec::is_empty) {
            continue;
        }
        let grid = group_grid(spec, group, d, area);
        let head = if !words.is_empty() || subfolder(group) {
            d.px(30)
        } else {
            0
        };
        if !sections.is_empty() {
            offset = offset.saturating_add(d.px(12));
        }
        let part = Section {
            group,
            matches,
            grid,
            offset,
            head,
        };
        offset = offset
            .saturating_add(head)
            .saturating_add(grid.height(part.len()));
        sections.push(part);
    }
    (sections, offset.saturating_add(d.px(11)))
}

// Layout information shared by painting and keyboard/range selection. The
// hit-test list alone contains only the viewport, not all search results.
pub(super) struct Entry<'a> {
    pub(super) item: &'a Value,
    pub(super) group: &'a str,
    pub(super) rect: Rect,
}
impl Entry<'_> {
    pub(super) fn key(&self) -> &str {
        text(self.item, "id")
    }
    pub(super) fn hit(&self, win: &str) -> Hit {
        Hit::Item(win.into(), self.group.into(), self.key().into())
    }
}
pub(super) struct Order<'a> {
    pub(super) items: Vec<Entry<'a>>,
    pub(super) viewport: i32,
    pub(super) limit: i32,
}

struct Frame {
    current: usize,
    search: bool,
    bar: i32,
    tabs: i32,
    area: Rect,
}
fn frame(groups: &[&Value], active: &str, query: &str, d: Dpi, bounds: Rect) -> Frame {
    let current = groups
        .iter()
        .position(|g| text(g, "id") == active)
        .unwrap_or(0);
    let search = !query.trim().is_empty();
    let bar = d.px(40);
    let tabs = if groups.len() > 1 && !search {
        d.px(36)
    } else {
        0
    };
    let pad = d.px(11);
    let area = rect(
        pad,
        bar + tabs,
        (bounds.w - 2 * pad).max(1),
        (bounds.h - bar - tabs - d.px(1)).max(1),
    );
    Frame {
        current,
        search,
        bar,
        tabs,
        area,
    }
}

fn content_bounds(spec: &Value, d: Dpi, mut r: Rect) -> Rect {
    if spec["temporary"] == true {
        r.h = (r.h - d.px(34)).max(1)
    }
    r
}

pub(super) fn order<'a>(
    groups: &[&'a Value],
    spec: &Value,
    query: &str,
    bounds: Rect,
    scale: f32,
) -> Order<'a> {
    let d = Dpi(scale.clamp(0.5, 8.));
    let Frame { current, area, .. } = frame(
        groups,
        text(spec, "selectedGroupId"),
        query,
        d,
        content_bounds(spec, d, bounds),
    );
    let (parts, height) = sections(spec, groups, current, query, d, area.w);
    let mut items = Vec::with_capacity(parts.iter().map(Section::len).sum());
    for section in &parts {
        let grid = section.grid;
        let group = text(section.group, "id");
        for n in 0..section.len() {
            let Some(item) = section.item(n) else {
                continue;
            };
            if text(item, "id").is_empty() {
                continue;
            }
            let top = section.offset + section.head + (n as i32 / grid.cols) * grid.pitch();
            items.push(Entry {
                group,
                item,
                rect: grid.cell(area.x, top, n as i32 % grid.cols),
            });
        }
    }
    Order {
        items,
        viewport: area.h,
        limit: (height - area.h).max(0),
    }
}

// The painter is local to the window. Only the final hit regions are
// translated into the desktop's virtual coordinate space.
pub(super) fn header_height(scale: f32) -> i32 {
    Dpi(scale.clamp(0.5, 8.)).px(40)
}

struct Board<'a> {
    activity: &'a super::activity::Activity,
    p: Painter,
    id: &'a str,
    bounds: Rect,
    d: Dpi,
    clip: Rect,
    hover: Option<&'a Hit>,
    drop: Option<&'a Hit>,
    hits: Vec<(Rect, Hit)>,
    visible: Vec<String>,
    resolved: usize,
}

impl Board<'_> {
    fn clip(&mut self, r: Rect) {
        self.clip = r;
        self.p.set_clip(r.x, r.y, r.w, r.h);
    }
    fn unclip(&mut self) {
        self.clip = rect(0, 0, self.bounds.w, self.bounds.h);
        self.p.reset_clip();
    }
    fn mark(&mut self, r: Rect, hit: Hit) {
        if let Some(mut region) = clip(r, self.clip) {
            region.x = region.x.saturating_add(self.bounds.x);
            region.y = region.y.saturating_add(self.bounds.y);
            self.hits.push((region, hit));
        }
    }
    fn box_fill(&mut self, r: Rect, radius: i32, fill: u32) {
        if r.w > 0 && r.h > 0 {
            self.p.round(r.x, r.y, r.w, r.h, self.d.px(radius), fill);
        }
    }
    fn edge(&mut self, r: Rect, radius: i32, color: u32) {
        if r.w > 0 && r.h > 0 {
            self.p.outline(r.x, r.y, r.w, r.h, self.d.px(radius), color);
        }
    }
    fn label(&mut self, r: Rect, size: i32, color: u32, value: &str, bold: bool, center: bool) {
        if r.w > 0 && r.h > 0 {
            self.p.text(
                r.x,
                r.y,
                r.w,
                r.h,
                self.d.px(size),
                color,
                value,
                bold,
                center,
            );
        }
    }
    fn glyph(&mut self, r: Rect, size: i32, color: u32, value: &str) {
        self.p
            .symbol(r.x, r.y, r.w, r.h, self.d.px(size), color, value);
    }
    fn tool(&mut self, r: Rect, key: &'static str, value: &str, size: i32, highlight: bool) {
        let hit = Hit::Tool(self.id.to_owned(), key);
        let hot = self.hover == Some(&hit);
        if hot {
            self.box_fill(
                r,
                7,
                if key == "close" {
                    0xeea03649
                } else {
                    0x25ffffff
                },
            );
        }
        self.glyph(
            r,
            size,
            if hot {
                INK
            } else if highlight {
                MINT
            } else {
                0xffe4eef8
            },
            value,
        );
        self.mark(r, hit);
    }
    fn shell(&mut self, spec: &Value, bar: i32, tabs: i32) {
        let (w, h) = (self.bounds.w, self.bounds.h);
        let frame = rect(0, 0, w, h);
        let a = background_opacity(spec).clamp(0.10, 0.95);
        // Clip strips of the same rounded rectangle instead of stacking
        // translucent rows. This preserves the wallpaper's actual colours.
        for (top, bottom, tint) in [(0, bar, 0.16), (bar, bar + tabs, 0.08), (bar + tabs, h, 0.)] {
            if top >= bottom {
                continue;
            }
            self.clip(rect(0, top, w, bottom - top));
            self.box_fill(frame, 13, alpha(a + tint) | DEEP);
        }
        self.unclip();
        let body = Hit::Body(self.id.to_owned());
        let dropping = self.drop == Some(&body);
        if dropping {
            self.box_fill(frame, 13, 0x1643dbaf);
        }
        self.edge(frame, 13, if dropping { MINT } else { HAIRLINE });
        if h > bar {
            self.box_fill(rect(0, bar - 1, w, 1), 0, 0x24ffffff);
        }
        self.mark(frame, body);
        self.mark(rect(0, 0, w, bar), Hit::Header(self.id.to_owned()));
    }
    fn header(
        &mut self,
        spec: &Value,
        groups: &[&Value],
        bar: i32,
        query: &str,
        locked: bool,
        counts: (usize, usize),
    ) {
        let d = self.d;
        let width = self.bounds.w;
        let small = width < d.px(460);
        let temporary = spec["temporary"] == true;
        let pinned = matches!(groups,[only] if only["kind"]=="search");
        let mut x = width - d.px(8);
        let step = d
            .px(if small { 27 } else { 30 })
            .min((width - d.px(40)).max(0) / 6);
        let gap = d.px(if small { 1 } else { 3 });
        for (key, value, size, accent) in [
            ("close", "\u{e711}", 13, false),
            ("more", "\u{e712}", 16, false),
            ("settings", "\u{e713}", 15, false),
            if pinned {
                ("refresh", "\u{e72c}", 15, false)
            } else {
                ("add", "\u{e710}", 16, true)
            },
            ("search", "\u{e721}", 15, !query.is_empty()),
            (
                "fold",
                if spec["autoFold"] == true {
                    "\u{e718}"
                } else {
                    "\u{e70e}"
                },
                14,
                spec["autoFold"] == true,
            ),
        ] {
            if temporary && matches!(key, "fold" | "add" | "settings" | "more") {
                continue;
            }
            x -= step;
            self.tool(
                rect(x, (bar - step) / 2, step, step),
                key,
                value,
                size,
                accent,
            );
            x -= gap;
        }
        if let [g] = groups
            && pinned
            && query.is_empty()
        {
            for (enabled, key, symbol) in [
                (g["more"] == true, "next-page", "\u{e76c}"),
                (
                    g["offset"].as_u64().unwrap_or(0) > 0,
                    "prev-page",
                    "\u{e76b}",
                ),
            ] {
                if enabled {
                    x -= step;
                    self.tool(rect(x, (bar - step) / 2, step, step), key, symbol, 13, true);
                    x -= gap;
                }
            }
        }
        let left = d.px(if small { 9 } else { 13 });
        let gap = d.px(2);
        let mark = d.px(15);
        let dot = (mark - gap) / 2;
        if pinned {
            self.glyph(rect(left, 0, mark, bar), 14, MINT, "\u{e718}");
        } else {
            for (col, row, color) in [
                (0, 0, MINT),
                (1, 0, 0x8b75e4c7),
                (0, 1, 0x8b75e4c7),
                (1, 1, MINT),
            ] {
                self.box_fill(
                    rect(
                        left + col * (dot + gap),
                        (bar - mark) / 2 + row * (dot + gap),
                        dot,
                        dot,
                    ),
                    2,
                    color,
                );
            }
        }
        let mut left = left + mark + d.px(8);
        if !query.is_empty() {
            let field = rect(left, d.px(5), x - left - gap, bar - d.px(10));
            self.box_fill(field, 7, 0xdd172531);
            self.edge(field, 7, 0x9182d9c9);
            let raw = query.trim_start();
            let caption = if raw.is_empty() {
                t("搜索当前组件", "Search this widget")
            } else {
                raw
            };
            let tail = d.px(24);
            let (n, total) = counts;
            let mut room = field.w - tail - d.px(11);
            if !raw.is_empty() {
                let count = if n > 0 {
                    crate::i18n::fmt!("已选 {n} / {total} 项","{n} of {total} selected";n,total)
                } else {
                    let n = total;
                    crate::i18n::fmt!("{n} 项结果","{n} results";n)
                };
                let badge = self.p.measure(&count, d.px(11), false) + d.px(14);
                // Small widgets keep the input and Clear control usable.
                if room >= d.px(75) + badge {
                    room -= badge;
                    self.label(
                        rect(left + d.px(9) + room, 0, badge, bar),
                        11,
                        if n > 0 { MINT } else { SUB },
                        &count,
                        false,
                        true,
                    );
                }
            }
            let r = rect(left + d.px(9), 0, room, bar);
            self.label(
                r,
                12,
                if raw.is_empty() { SUB } else { INK },
                caption,
                false,
                false,
            );
            if !raw.is_empty() {
                self.tool(
                    rect(field.x + field.w - tail, (bar - tail) / 2, tail, tail),
                    "clear",
                    "\u{e711}",
                    11,
                    false,
                );
            }
            return;
        }
        let caption = crate::desktop_data::widget_title(
            spec["title"].as_str(),
            match groups {
                [only] => Some(title(only)),
                _ => None,
            },
        );
        let fresh = groups
            .iter()
            .map(|g| self.activity.count(text(g, "id")))
            .sum::<usize>();
        let writing = groups
            .iter()
            .map(|g| self.activity.downloads(text(g, "id")))
            .sum::<usize>();
        let count = if writing > 0 {
            if fresh > 0 {
                format!("+{fresh}  ↓{writing}")
            } else {
                format!("↓{writing}")
            }
        } else if fresh > 0 {
            format!("+{fresh}")
        } else if let [g] = groups {
            let offset = g["offset"].as_u64().unwrap_or_default();
            if offset > 0 && !items(g).is_empty() {
                format!("{}–{}", offset + 1, offset + items(g).len() as u64)
            } else if g["more"] == true {
                format!("{}+", items(g).len())
            } else {
                items(g).len().to_string()
            }
        } else {
            String::new()
        };
        let badge = if count.is_empty() {
            0
        } else {
            self.p.measure(&count, d.px(11), false) + d.px(10)
        };
        if locked && !temporary {
            self.glyph(rect(left, 0, d.px(16), bar), 11, SUB, "\u{e72e}");
            left += d.px(18);
        }
        let room = x - left - badge - d.px(6);
        if room > 0 {
            let len = self.p.measure(caption, d.px(13), true).min(room);
            self.label(rect(left, 0, len, bar), 13, INK, caption, true, false);
            self.label(
                rect(left + len, 0, badge, bar),
                11,
                if fresh > 0 || writing > 0 { MINT } else { SUB },
                &count,
                false,
                true,
            );
        }
    }

    fn tabs(&mut self, groups: &[&Value], active: usize, y: i32, h: i32) {
        let d = self.d;
        let margin = d.px(5);
        let gap = d.px(5);
        let mut left = margin;
        let mut area = self.bounds.w - 2 * left;
        let min = d.px(if self.bounds.w < d.px(460) { 94 } else { 106 });
        let button = d.px(25);
        let overflow = (area + gap) / (min + gap) < groups.len() as i32;
        if overflow {
            self.tool(
                rect(left, y + (h - button) / 2, button, button),
                "prev",
                "\u{e76b}",
                13,
                false,
            );
            self.tool(
                rect(
                    self.bounds.w - margin - button,
                    y + (h - button) / 2,
                    button,
                    button,
                ),
                "next",
                "\u{e76c}",
                13,
                false,
            );
            left += button + gap;
            area -= 2 * (button + gap);
        }
        let slots = (((area + gap) / (min + gap)).max(1) as usize).min(groups.len());
        if slots == 0 || area <= 0 {
            return;
        }
        let start = active.saturating_sub(slots / 2).min(groups.len() - slots);
        let tab = |i: usize| ((area + gap) as usize * i / slots) as i32;
        for (i, g) in groups[start..start + slots].iter().enumerate() {
            let r = rect(
                left + tab(i),
                y + d.px(3),
                tab(i + 1) - tab(i) - gap,
                h - 2 * d.px(3),
            );
            let hit = Hit::Tab(self.id.into(), text(g, "id").into());
            let on = start + i == active;
            if self.drop == Some(&hit) {
                self.box_fill(r, 7, DROP);
                self.edge(r, 7, MINT);
            } else if on {
                self.box_fill(r, 7, 0x27d8fff2);
                self.edge(r, 7, 0x1afcffff);
            } else if self.hover == Some(&hit) {
                self.box_fill(r, 7, 0x1af6fffe);
            }
            self.mark(r, hit);
            let fresh = self.activity.count(text(g, "id"));
            let writing = self.activity.downloads(text(g, "id"));
            let count = if fresh > 0 {
                format!("+{fresh}")
            } else if writing > 0 {
                format!("↓{writing}")
            } else {
                items(g).len().to_string()
            };
            let count_w = self.p.measure(&count, d.px(11), false) + d.px(2);
            let icon_w = d.px(15);
            let reserve = d.px(10) + icon_w + count_w + gap * 2;
            let label = title(g);
            let w = self
                .p
                .measure(label, d.px(13), on)
                .min((r.w - reserve).max(0));
            if w < d.px(12) {
                self.label(r, 12, INK, label, on, true);
                continue;
            }
            let first = r.x + (r.w - icon_w - gap * 2 - w - count_w) / 2;
            let side = d.px(6);
            let step = d.px(7);
            let start = first + 1;
            let top = r.y + (r.h - step - side) / 2;
            // Twin folders and a small connector echo the mapped-tab motif.
            self.box_fill(rect(start, top, d.px(1).max(1), step + side / 2), 0, MINT);
            self.box_fill(rect(start, top + side / 2, step, 1), 0, MINT);
            self.box_fill(rect(start, top + side / 2 + step, step, 1), 0, MINT);
            self.box_fill(rect(start + step, top, side, side), 1, MINT);
            self.box_fill(rect(start + step, top + step, side, side), 1, 0xdd75e4c7);
            let left = first + icon_w + gap;
            self.label(
                rect(left, r.y, w, r.h),
                13,
                if on { INK } else { 0xffe1e9f2 },
                label,
                on,
                true,
            );
            self.label(
                rect(left + w + gap, r.y, count_w, r.h),
                11,
                if fresh > 0 || writing > 0 {
                    MINT
                } else if on {
                    0xffccf0e6
                } else {
                    SUB
                },
                &count,
                false,
                true,
            );
        }
        if overflow {
            let start_x = left + (area as i64 * start as i64 / groups.len() as i64) as i32;
            let len = (area as i64 * slots as i64 / groups.len() as i64) as i32;
            self.box_fill(rect(start_x, y + h - 2, len.max(d.px(6)), 2), 1, 0x8d75e4c7);
        }
    }
    fn caption(&mut self, part: &Section, r: Rect, search: bool) {
        let d = self.d;
        let g = part.group;
        let mut inner = r;
        let button = d.px(25);
        if search {
            let hit = Hit::Tab(self.id.into(), text(g, "id").into());
            if self.hover == Some(&hit) {
                self.box_fill(r, 6, HOVER);
            }
            self.mark(r, hit);
            self.glyph(rect(r.x, r.y, button, r.h), 14, MINT, "\u{e8b7}");
        } else {
            let top = r.y + (r.h - button) / 2;
            self.tool(rect(r.x, top, button, button), "up", "\u{e74a}", 14, false);
            self.tool(
                rect(r.x + r.w - button, top, button, button),
                "open",
                "\u{e8a7}",
                14,
                false,
            );
            inner.w -= button + d.px(4);
        }
        inner.x += button + d.px(4);
        inner.w -= button + d.px(4);
        let folder = text(g, "path")
            .trim_end_matches(['\\', '/'])
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default();
        let heading = if subfolder(g) {
            format!("{}  /  {folder}", title(g))
        } else {
            title(g).to_string()
        };
        let count = part.len().to_string();
        let count_w = self.p.measure(&count, d.px(11), false) + d.px(10);
        let len = self
            .p
            .measure(&heading, d.px(13), true)
            .min(inner.w - count_w);
        if len > 0 {
            self.label(rect(inner.x, r.y, len, r.h), 13, INK, &heading, true, false);
            self.label(
                rect(inner.x + len, r.y, count_w, r.h),
                11,
                SUB,
                &count,
                false,
                true,
            );
        }
    }
    fn tile(
        &mut self,
        r: Rect,
        g: &Value,
        item: &Value,
        grid: Grid,
        on: bool,
        icons: &HashMap<String, Bitmap>,
    ) {
        let d = self.d;
        let key = text(item, "id");
        let hit = Hit::Item(self.id.into(), text(g, "id").into(), key.into());
        if self.drop == Some(&hit) {
            self.box_fill(r, 9, DROP);
            self.edge(r, 9, MINT);
        } else if on || self.hover == Some(&hit) {
            self.box_fill(r, 9, if on { SELECT } else { HOVER });
            self.edge(r, 9, if on { SEL_EDGE } else { HAIRLINE });
        }
        self.mark(r, hit);
        let edge = grid.edge.min(r.w).min(r.h);
        let path = text(item, "path");
        if !path.is_empty() {
            self.visible.push(path.to_owned());
        }
        let icon = if grid.list {
            rect(r.x + d.px(10), r.y + (r.h - edge) / 2, edge, edge)
        } else {
            rect(r.x + (r.w - edge) / 2, r.y + d.px(6), edge, edge)
        };
        let name = title(item);
        if let Some(image) = icons.get(path) {
            self.p.image(icon.x, icon.y, edge, image);
            self.resolved += 1;
        } else if item["isDir"] == true {
            self.glyph(
                icon,
                if grid.list { 18 } else { 31 },
                0xffffce57,
                "\u{e8b7}",
            );
        } else {
            let colors = [
                0xff166766, 0xff3b5993, 0xff704898, 0xff8a4836, 0xff516630, 0xff905671,
            ];
            let hash = name
                .chars()
                .take(18)
                .fold(0usize, |h, c| h.wrapping_mul(31).wrapping_add(c as usize));
            let inset = (edge / 14).max(1);
            let badge = rect(
                icon.x + inset,
                icon.y + inset,
                edge - inset * 2,
                edge - inset * 2,
            );
            self.box_fill(
                badge,
                if grid.list { 4 } else { 9 },
                colors[hash % colors.len()],
            );
            self.edge(badge, if grid.list { 4 } else { 9 }, HAIRLINE);
            let ch = name
                .chars()
                .find(|c| c.is_alphanumeric())
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            self.label(
                badge,
                if grid.list {
                    11
                } else if edge < d.px(40) {
                    15
                } else {
                    21
                },
                INK,
                &ch,
                true,
                true,
            );
        }
        if self.activity.writing(text(g, "id"), key) {
            let size = d.px(16);
            let spot = rect(
                icon.x + edge - size / 2,
                icon.y + if grid.list { 0 } else { d.px(1) },
                size,
                size,
            );
            self.box_fill(spot, 8, 0xff183533);
            self.glyph(spot, 11, MINT, "\u{e896}");
        } else if self.activity.new_item(text(g, "id"), key) {
            let size = d.px(9);
            let spot = rect(
                icon.x + edge - size / 2,
                icon.y + if grid.list { 0 } else { d.px(1) },
                size,
                size,
            );
            self.box_fill(spot, 5, MINT);
            self.edge(spot, 5, 0xff183533);
        }
        if grid.list {
            let left = icon.x + edge + d.px(11);
            if g["kind"] == "search" {
                let width = r.x + r.w - left - d.px(5);
                let top = r.y + (r.h - d.px(34)) / 2;
                self.label(
                    rect(left, top, width, d.px(18)),
                    13,
                    INK,
                    name,
                    false,
                    false,
                );
                let path = location(text(item, "parent"), |s| {
                    self.p.measure(s, d.px(11), false) + d.px(2) <= width
                });
                self.label(
                    rect(left, top + d.px(18), width, d.px(16)),
                    11,
                    SUB,
                    &path,
                    false,
                    false,
                );
                return;
            }
            self.label(
                rect(left, r.y, r.x + r.w - left - d.px(5), r.h),
                13,
                INK,
                name,
                false,
                false,
            );
        } else {
            let pad = d.px(5);
            let w = (self.p.measure(name, d.px(12), false) + 2 * pad + d.px(1)).min(r.w - d.px(4));
            let label = rect(r.x + (r.w - w) / 2, icon.y + edge + d.px(7), w, d.px(18));
            self.box_fill(label, 5, 0x85080e17);
            self.label(
                rect(label.x + pad, label.y, label.w - 2 * pad, label.h),
                12,
                INK,
                name,
                false,
                true,
            );
        }
    }
    fn body(
        &mut self,
        area: Rect,
        sections: &[Section],
        search: bool,
        selected: &HashSet<String>,
        icons: &HashMap<String, Bitmap>,
        scroll: i32,
    ) {
        let d = self.d;
        self.clip(area);
        if sections.is_empty() {
            self.label(
                rect(area.x, area.y + d.px(34), area.w, d.px(28)),
                13,
                SUB,
                t("没有符合条件的项目", "No matching items"),
                false,
                true,
            );
        }
        for (index, part) in sections.iter().enumerate() {
            let grid = part.grid;
            let y = area.y + part.offset - scroll;
            if y >= area.y + area.h {
                break;
            }
            if y + part.head + grid.height(part.len()) < area.y && part.len() > 0 {
                continue;
            }
            if index > 0 {
                self.box_fill(rect(area.x, y - d.px(6), area.w, 1), 0, HAIRLINE);
            }
            if part.head != 0 && y + part.head > area.y {
                self.caption(part, rect(area.x, y, area.w, part.head), search);
            }
            let top = y + part.head;
            if part.len() == 0 {
                let message = part.group["error"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| t("此文件夹为空", "This folder is empty"));
                self.label(
                    rect(area.x, top + d.px(31), area.w, d.px(24)),
                    13,
                    SUB,
                    message,
                    false,
                    true,
                );
                continue;
            }
            for row in grid.range(part.len(), top, area) {
                for col in 0..grid.cols {
                    let n = (row * grid.cols + col) as usize;
                    let Some(item) = part.item(n) else { break };
                    let cell = grid.cell(area.x, top + row * grid.pitch(), col);
                    if clip(cell, area).is_some() {
                        self.tile(
                            cell,
                            part.group,
                            item,
                            grid,
                            selected.contains(text(item, "id")),
                            icons,
                        );
                    }
                }
            }
        }
        self.unclip();
    }
    fn scrollbar(&mut self, area: Rect, scroll: i32, max: i32) {
        if max <= 0 || area.h < self.d.px(30) {
            return;
        }
        let d = self.d;
        let track = rect(
            self.bounds.w - d.px(11),
            area.y + d.px(6),
            d.px(10),
            area.h - d.px(12),
        );
        let h = ((track.h as i64 * area.h as i64) / (area.h + max) as i64)
            .max(d.px(16) as i64)
            .min(track.h as i64) as i32;
        let y = track.y + (((track.h - h) as i64 * scroll as i64) / max as i64) as i32;
        let hit = Hit::Tool(self.id.to_owned(), "scroll");
        let hot = self.hover == Some(&hit);
        let w = d.px(if hot { 5 } else { 3 });
        self.box_fill(
            rect(track.x + (track.w - w) / 2, y, w, h),
            2,
            if hot { 0xb8e3f0fc } else { 0x66e3f0fc },
        );
        self.mark(track, hit);
    }
    fn visit_footer(&mut self, spec: &Value, selected: usize) {
        let d = self.d;
        let h = d.px(34);
        let w = self.bounds.w;
        let y = self.bounds.h - h;
        let pad = d.px(14);
        let size = d.px(26);
        self.box_fill(rect(0, y, w, 1), 0, HAIRLINE);
        let mut end = w - pad;
        let count = spec["widgetCount"].as_u64().unwrap_or_default();
        if count > 1 {
            let index = spec["widgetIndex"].as_u64().unwrap_or_default() + 1;
            let label = format!("{index} / {count}");
            let width = self.p.measure(&label, d.px(12), false) + d.px(14);
            let top = y + (h - size) / 2;
            end -= size;
            self.tool(
                rect(end, top, size, size),
                "next-widget",
                "\u{e76c}",
                12,
                false,
            );
            end -= width;
            self.label(rect(end, y, width, h), 12, INK, &label, false, true);
            end -= size;
            self.tool(
                rect(end, top, size, size),
                "back-widget",
                "\u{e76b}",
                12,
                false,
            );
            end -= d.px(10);
        } else {
            let esc = self.p.measure("Esc", d.px(11), false) + d.px(16);
            end -= esc;
            self.edge(rect(end, y + d.px(7), esc, h - d.px(14)), 5, HAIRLINE);
            self.label(rect(end, y, esc, h), 11, SUB, "Esc", false, true);
            end -= d.px(8);
        }
        if matches!(spec["kind"].as_str(), Some("clock" | "countdown")) {
            if count > 1 {
                self.label(
                    rect(pad, y, end - pad, h),
                    12,
                    SUB,
                    t("按 Esc 收起", "Press Esc to dismiss"),
                    false,
                    false,
                );
            }
            return;
        }
        if spec["kind"] == "weather" {
            self.label(
                rect(pad, y, end - pad, h),
                12,
                SUB,
                t("用 ← → 切换预报", "Use ← → to switch forecasts"),
                false,
                false,
            );
            return;
        }
        let mut x = pad;
        if selected > 0 {
            let label = crate::i18n::fmt!("已选 {selected} 项","{selected} selected";selected);
            let width = self.p.measure(&label, d.px(12), false) + d.px(6);
            self.label(rect(x, y, width, h), 12, MINT, &label, false, false);
            x += width + d.px(7)
        } else {
            self.glyph(rect(x, y, d.px(15), h), 13, MINT, "\u{e8da}");
            x += d.px(22)
        }
        self.label(
            rect(x, y, end - x, h),
            12,
            SUB,
            t("拖出文件后自动收起", "Drag files out to dismiss"),
            false,
            false,
        );
    }
    fn resize(&mut self) {
        let d = self.d;
        let w = self.bounds.w;
        let h = self.bounds.h;
        let size = d.px(18);
        let hit = Hit::Resize(self.id.to_owned());
        let color = if self.hover == Some(&hit) {
            INK
        } else {
            0x88d2e0ee
        };
        for len in [5, 10] {
            let len = d.px(len);
            for i in 0..len {
                self.p
                    .round(w - d.px(5) - len + i, h - d.px(6) - i, 2, 2, 1, color);
            }
        }
        self.mark(rect(w - size, h - size, size, size), hit);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    spec: &Value,
    groups: &[&Value],
    bounds: Rect,
    scale: f32,
    active: &str,
    scroll: i32,
    query: &str,
    selected: &HashSet<String>,
    hover: Option<&Hit>,
    drop: Option<&Hit>,
    icons: &HashMap<String, Bitmap>,
    activity: &super::activity::Activity,
) -> Option<Output> {
    if !scale.is_finite() || scale <= 0.0 || bounds.w <= 0 || bounds.h <= 0 {
        return None;
    }
    let d = Dpi(scale.clamp(0.5, 8.));
    let id = spec["id"].as_str()?;
    let p = Painter::new(bounds.w, bounds.h)?;
    let mut board = Board {
        activity,
        p,
        id,
        bounds,
        d,
        clip: rect(0, 0, bounds.w, bounds.h),
        hover,
        drop,
        hits: vec![],
        visible: vec![],
        resolved: 0,
    };
    let Frame {
        current,
        search,
        bar,
        tabs,
        area,
    } = frame(groups, active, query, d, content_bounds(spec, d, bounds));
    let locked = spec["windowLocked"] == true;
    if bounds.h <= bar {
        board.shell(spec, bar, 0);
        board.header(spec, groups, bar, "", locked, (0, 0));
        return Some(Output {
            bitmap: board.p.finish(),
            hits: board.hits,
            max_scroll: 0,
            visible: vec![],
            resolved: 0,
        });
    }
    board.shell(spec, bar, tabs);
    let (sections, height) = sections(spec, groups, current, query, d, area.w);
    let mut counts = (0, 0);
    if search {
        for part in &sections {
            counts.1 += part.len();
            if !selected.is_empty() {
                counts.0 += (0..part.len())
                    .filter_map(|index| part.item(index))
                    .filter(|item| selected.contains(text(item, "id")))
                    .count();
            }
        }
    }
    board.header(spec, groups, bar, query, locked, counts);
    if tabs > 0 {
        board.tabs(groups, current, bar, tabs);
    }
    let max_scroll = (height - area.h).max(0);
    let scroll = scroll.clamp(0, max_scroll);
    board.body(area, &sections, search, selected, icons, scroll);
    board.scrollbar(area, scroll, max_scroll);
    if spec["temporary"] == true {
        board.visit_footer(spec, selected.len());
    }
    if !locked {
        board.resize();
    }
    Some(Output {
        bitmap: board.p.finish(),
        hits: board.hits,
        max_scroll,
        visible: board.visible,
        resolved: board.resolved,
    })
}

#[cfg(test)]
mod tests {
    use super::{Dpi, Grid, Hit, rect, render, sections};
    use serde_json::json;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn folder_and_weather_backgrounds_share_the_default_and_keep_saved_values() {
        for mut spec in [json!({"ids":["folder"]}), json!({"kind":"weather"})] {
            assert_eq!(super::background_opacity(&spec), 0.40);
            assert_eq!(super::alpha(super::background_opacity(&spec)), 0x66000000);
            for custom in [0.10, 0.32, 0.75, 0.84, 0.95] {
                spec["opacity"] = json!(custom);
                assert_eq!(super::background_opacity(&spec), custom);
            }
        }
    }

    #[test]
    fn compact_result_paths_distinguish_identical_names() {
        for name in ["下载", "桌面", "Screenshots"] {
            let text = format!(r"E:\a-very-long-parent\work\{name}");
            let value = super::location(&text, |s| s.chars().count() <= 20);
            assert!(value.starts_with("E:\\") && value.ends_with(name));
        }
        assert_eq!(super::location(r"C:\Images", |_| true), r"C:\Images");
        assert!(super::location(r"C:\very-long-folder", |s| s.len() < 9).ends_with("older"));
    }
    #[test]
    fn folded_bitmap_and_hit_regions_have_identical_height() {
        let group = json!({"id":"g","title":"Files","items":[{"id":"x","path":"x","title":"x"}]});
        for scale in [1., 1.25, 1.5, 2.] {
            let height = super::header_height(scale);
            let spec = json!({"id":"b","autoFold":true});
            let f = render(
                &spec,
                &[&group],
                rect(50, 100, super::Dpi(scale).px(380), height),
                scale,
                "g",
                123,
                "",
                &HashSet::new(),
                None,
                None,
                &HashMap::new(),
                &Default::default(),
            )
            .unwrap();
            assert!(f.visible.is_empty());
            assert!(f.hits.iter().all(|(r, h)| r.y >= 100
                && r.y + r.h <= 100 + height
                && matches!(h, Hit::Header(_) | Hit::Body(_) | Hit::Tool(..))));
            let tools = f
                .hits
                .iter()
                .filter(|(_, h)| matches!(h, Hit::Tool(..)))
                .collect::<Vec<_>>();
            assert_eq!(tools.len(), 6);
            for pair in tools.windows(2) {
                assert!(!pair[0].0.intersects(pair[1].0))
            }
        }
    }
    #[test]
    fn display_layout_rounding_and_virtual_rows() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for density in ["compact", "standard", "comfortable"] {
                for mode in ["large", "icons", "list"] {
                    let grid = Grid::new(Dpi(scale), 973, density, mode);
                    let last = grid.cell(11, 0, grid.cols - 1);
                    assert_eq!(last.x + last.w, 984);
                    for i in 1..grid.cols {
                        let a = grid.cell(11, 0, i - 1);
                        let b = grid.cell(11, 0, i);
                        assert_eq!(a.x + a.w + grid.gap, b.x)
                    }
                    let view = rect(11, 81, 973, 591);
                    let n = 120_000;
                    let rows = grid.range(n, view.y + view.h - grid.height(n), view);
                    assert_eq!(rows.end, grid.rows(n));
                    assert!(rows.len() < 22 && !rows.is_empty());
                }
            }
        }
    }
    #[test]
    fn search_applies_all_terms_across_only_the_requested_groups() {
        let a = json!({"id":"g1","title":"Game","items":[{"name":"Play.lnk"},{"name":"Note.txt"}]});
        let b = json!({"id":"g2","title":"编程","items":[{"name":"Play.js"},{"name":"Play.txt"}]});
        let spec = json!({"id":"main","view":"icons"});
        let (visible, _) = sections(&spec, &[&a, &b], 1, " ", Dpi(1.), 600);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].group["id"], "g2");
        assert_eq!(visible[0].head, 0);
        let (matched, _) = sections(&spec, &[&a, &b], 1, "PLAY", Dpi(1.), 600);
        assert_eq!(matched.len(), 2);
        assert_eq!(matched[0].len(), 1);
        assert_eq!(matched[1].len(), 2);
        let (single, _) = sections(&spec, &[&a, &b], 0, "编程 .TXT", Dpi(1.), 600);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].item(0).unwrap()["name"], "Play.txt");
    }
    #[test]
    fn hit_regions_are_absolute_clipped_and_unambiguous() {
        let items = (0..100)
            .map(|n| json!({"id":n.to_string(),"title":"text","path":format!("test-{n}")}))
            .collect::<Vec<_>>();
        let g = json!({"id":"a","title":"A","items":items});
        let h = json!({"id":"b","title":"B","items":[]});
        let mut spec = json!({"id":"board","view":"large"});
        let draw = |spec: &serde_json::Value, scroll| {
            render(
                spec,
                &[&g, &h],
                rect(87, 63, 760, 400),
                1.,
                "a",
                scroll,
                "",
                &HashSet::new(),
                None,
                None,
                &HashMap::new(),
                &Default::default(),
            )
            .unwrap()
        };
        let shot = draw(&spec, 12);
        assert!(shot.max_scroll > 0);
        assert!(shot.visible.len() < 100);
        assert_eq!(shot.resolved, 0);
        let mut file_count = 0;
        for (r, hit) in &shot.hits {
            assert!(r.x >= 87 && r.x + r.w <= 87 + 760);
            assert!(r.y >= 63 && r.y + r.h <= 63 + 400);
            if let Hit::Item(_, group, _) = hit {
                assert_eq!(group, "a");
                assert!(r.y >= 63 + 76);
                file_count += 1;
            }
        }
        assert_eq!(file_count, shot.visible.len());
        assert!(
            shot.hits
                .iter()
                .any(|(_, h)| matches!(h, Hit::Tool(_, "scroll")))
        );
        assert!(shot.hits.iter().any(|(_, h)| matches!(h, Hit::Resize(_))));
        spec["windowLocked"] = true.into();
        let last = draw(&spec, i32::MAX);
        assert!(!last.hits.iter().any(|(_, h)| matches!(h, Hit::Resize(_))));
        assert_eq!(last.visible.last().unwrap(), "test-99");
    }
}
