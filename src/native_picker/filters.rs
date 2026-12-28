//! Search conditions belong to one pane and travel with its navigation history.
//! Push restrictions into the index, before counting and pagination.
mod coverage;
mod location;
mod results;
use location::Scope;

use super::{
    Browser, Input, InputEvent, InputState,
    view::{Palette, field, glyph, icon_button},
};
use crate::i18n::t;
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Time::{FileTimeToSystemTime, SystemTimeToFileTime, TzSpecificLocalTimeToSystemTimeEx},
    },
};

const LIMIT: usize = 500;
const MIB: u64 = 1024 * 1024;
const EXTENSIONS: [&str; 10] = [
    "txt doc docx docm odt rtf md pages wps epub",
    "xls xlsx xlsm xlsb ods csv tsv et numbers",
    "ppt pptx pptm pps ppsx odp key dps",
    "pdf",
    "jpg jpeg png gif webp bmp tiff tif avif heic heif svg ico psd dng raw",
    "mp4 mkv mov avi webm wmv m4v mpg mpeg ts flv mts m2ts 3gp",
    "mp3 m4a wav flac ogg opus aac aiff wma mid",
    "zip 7z rar tar gz bz2 xz zst tgz cab lzma iso",
    "exe msi msix msixbundle appx appxbundle apk apks xapk aab dmg pkg deb rpm",
    "js ts jsx tsx html htm css vue java cs py rs go c h cpp hpp json xml toml yaml yml sh ps1 sql php rb swift kt",
];
fn types() -> [&'static str; 10] {
    [
        t("文档", "Documents"),
        t("表格", "Sheets"),
        t("演示", "Presentations"),
        "PDF",
        t("图片", "Images"),
        t("视频", "Videos"),
        t("音频", "Audio"),
        t("压缩包", "Archives"),
        t("安装包", "Installers"),
        t("代码", "Code"),
    ]
}
fn dates() -> [&'static str; 7] {
    [
        t("不限", "Any"),
        t("今天", "Today"),
        t("昨天", "Yesterday"),
        t("近 7 天", "Last 7 days"),
        t("近 30 天", "Last 30 days"),
        t("本月", "This month"),
        t("今年", "This year"),
    ]
}
fn sizes() -> [&'static str; 7] {
    [
        t("不限", "Any"),
        t("空文件", "Empty files"),
        "< 1 MB",
        "1–10 MB",
        "10–100 MB",
        "≥ 100 MB",
        "≥ 1 GB",
    ]
}
fn size_range(id: usize) -> (Option<u64>, Option<u64>) {
    match id {
        1 => (Some(0), Some(0)),
        2 => (Some(0), Some(MIB - 1)),
        3 => (Some(MIB), Some(10 * MIB - 1)),
        4 => (Some(10 * MIB), Some(100 * MIB - 1)),
        5 => (Some(100 * MIB), None),
        6 => (Some(1024 * MIB), None),
        _ => (None, None),
    }
}
// Shift calendar days before converting local midnights to UTC. A day at a
// daylight-saving change is not necessarily 24 hours in UTC.
fn midnight(mut date: SYSTEMTIME, delta: i64) -> Option<i64> {
    const DAY: i64 = 864_000_000_000;
    date.wHour = 0;
    date.wMinute = 0;
    date.wSecond = 0;
    date.wMilliseconds = 0;
    unsafe {
        let mut ft = FILETIME::default();
        if SystemTimeToFileTime(&date, &mut ft) == 0 {
            return None;
        }
        let ticks = (i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime);
        let shift = ticks.checked_add(DAY.checked_mul(delta)?)?;
        ft.dwHighDateTime = (shift >> 32) as u32;
        ft.dwLowDateTime = shift as u32;
        let mut utc = SYSTEMTIME::default();
        if FileTimeToSystemTime(&ft, &mut date) == 0
            || TzSpecificLocalTimeToSystemTimeEx(std::ptr::null(), &date, &mut utc) == 0
            || SystemTimeToFileTime(&utc, &mut ft) == 0
        {
            return None;
        }
        Some(
            ((i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime)) / 10_000
                - 11_644_473_600_000,
        )
    }
}
fn time_range(id: usize) -> Option<(i64, i64)> {
    let mut d = SYSTEMTIME::default();
    unsafe {
        GetLocalTime(&mut d);
    }
    let end = midnight(d, if id == 2 { 0 } else { 1 })?;
    let delta = match id {
        1 => 0,
        2 => -1,
        3 => -6,
        4 => -29,
        5 => {
            d.wDay = 1;
            0
        }
        6 => {
            d.wDay = 1;
            d.wMonth = 1;
            0
        }
        _ => return None,
    };
    Some((midnight(d, delta)?, end))
}
fn tokens(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| ch.is_whitespace() || ",，;；|".contains(ch))
        .filter(|v| !v.is_empty())
}

fn day(text: &str, inclusive_end: bool) -> Result<Option<i64>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let invalid = || t("日期无效。", "Invalid date.").to_owned();
    let mut parts = text.trim().split(['-', '/']);
    let mut read = || {
        parts
            .next()
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(invalid)
    };
    let d = SYSTEMTIME {
        wYear: read()?,
        wMonth: read()?,
        wDay: read()?,
        ..Default::default()
    };
    if parts.next().is_some() || !(1601..=9999).contains(&d.wYear) {
        return Err(invalid());
    }
    midnight(d, i64::from(inclusive_end))
        .map(Some)
        .ok_or_else(invalid)
}

fn megabytes(text: &str, lower: bool) -> Result<Option<u64>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let value = text
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0. && *n < (i64::MAX as f64) / (MIB as f64))
        .ok_or_else(|| t("请输入有效的文件大小。", "Enter a valid file size.").to_owned())?
        * MIB as f64;
    Ok(Some(if lower { value.ceil() } else { value.floor() } as u64))
}

#[derive(Clone, Default, PartialEq)]
pub(super) struct Query {
    pub(super) order: Option<(super::Sort, bool)>,
    scope: Scope,
    kind: usize,
    groups: BTreeSet<usize>,
    date: usize,
    size: usize,
    pinyin: bool,
    extra: String,
    exclude: String,
    range: [String; 4],
    pub(super) offset: usize,
}
impl Query {
    fn count(&self) -> usize {
        self.condition_count() + usize::from(matches!(self.scope, Scope::Drives(_)))
    }
    fn condition_count(&self) -> usize {
        self.groups.len()
            + usize::from(self.kind != 0)
            + usize::from(self.date != 0)
            + usize::from(self.size != 0)
            + usize::from(!self.extra.trim().is_empty())
            + usize::from(!self.exclude.trim().is_empty())
    }
    fn request(&self, term: &str, path: &str, hidden: bool) -> Result<Option<Value>, String> {
        // Choosing a location by itself must not enumerate or count an entire drive.
        if term.trim().is_empty() && self.condition_count() == 0 {
            return Ok(None);
        }
        let mut ext = BTreeSet::new();
        if self.kind != 2 {
            for &id in &self.groups {
                ext.extend(EXTENSIONS[id].split_whitespace().map(str::to_owned));
            }
            for raw in tokens(&self.extra) {
                let suffix = raw.trim_start_matches("*.").trim_start_matches('.');
                if suffix.is_empty()
                    || suffix.contains(['.', '*', '?', '/', '\\', ':', '"', '<', '>'])
                    || suffix.len() > 160
                {
                    return Err(t(
                        "扩展名请用空格分隔，例如 jpg png。",
                        "Separate extensions with spaces, for example jpg png.",
                    )
                    .to_owned());
                }
                ext.insert(suffix.to_lowercase());
            }
        }
        let mut filters = json!({});
        if self.kind == 2 {
            filters["kind"] = json!("folder");
        } else if self.kind == 1 || !ext.is_empty() || self.size != 0 {
            filters["kind"] = json!("file");
        }
        if !ext.is_empty() {
            filters["extensions"] = json!(ext);
        }
        let excluded: Vec<_> = tokens(&self.exclude).collect();
        if !excluded.is_empty() {
            filters["excludeWords"] = json!(excluded);
        }
        if self.kind != 2 {
            let (min, max) = if self.size == 7 {
                let min = megabytes(&self.range[2], true)?;
                let max = megabytes(&self.range[3], false)?;
                if min.zip(max).is_some_and(|(a, b)| a > b) {
                    return Err(t(
                        "最小值不能超过最大值。",
                        "The minimum cannot exceed the maximum.",
                    )
                    .into());
                }
                (min, max)
            } else {
                size_range(self.size)
            };
            if let Some(n) = min {
                filters["minBytes"] = json!(n);
            }
            if let Some(n) = max {
                filters["maxBytes"] = json!(n);
            }
        }
        if self.date == 7 {
            let from = day(&self.range[0], false)?;
            let before = day(&self.range[1], true)?;
            if from.zip(before).is_some_and(|(a, b)| a >= b) {
                return Err(t(
                    "起始日期不能晚于结束日期。",
                    "Start date cannot be later than end date.",
                )
                .into());
            }
            if let Some(n) = from {
                filters["modifiedFrom"] = json!(n);
            }
            if let Some(n) = before {
                filters["modifiedBefore"] = json!(n);
            }
        } else if self.date != 0 {
            let (from, to) =
                time_range(self.date).ok_or_else(|| t("日期无效。", "Invalid date.").to_owned())?;
            filters["modifiedFrom"] = json!(from);
            filters["modifiedBefore"] = json!(to);
        }
        if term.trim().is_empty() && filters == json!({}) {
            return Ok(None);
        }
        let mut q = json!({"query":term,"showHidden":hidden,"filters":filters,"limit":LIMIT,
          "offset":self.offset,"includeCount":true,"matchMode":if self.pinyin{"pinyin"}else{"literal"},
          "fuzzyFallback":false});
        if let Some((order, descending)) = self.order {
            q["order"] = json!(match order {
                super::Sort::Name => "name",
                super::Sort::Type => "type",
                super::Sort::Size => "size",
                super::Sort::Time => "modified",
            });
            q["descending"] = json!(descending);
        }
        self.scope.apply(&mut q, path);
        Ok(Some(q))
    }
}
#[derive(Default, Clone)]
pub(super) struct Page {
    more: bool,
    count: Option<u64>,
    suggested: bool,
    building: bool,
    preparing: bool,
    limited: bool,
    covered: bool,
    passive: bool,
    status: String,
    coverage: Arc<coverage::Coverage>,
    pub(super) active: bool,
    version: u64,
    count_indexed: u64,
}
impl Page {
    fn update_diagnostics(&mut self, next: Self) -> bool {
        if self.status == next.status
            && self.building == next.building
            && self.passive == next.passive
            && self.coverage == next.coverage
        {
            return false;
        }
        self.status = next.status;
        self.building = next.building;
        self.passive = next.passive;
        self.coverage = next.coverage;
        true
    }

    pub(super) fn read(data: &Value) -> Self {
        Self {
            more: data["hasMore"] == true,
            count: data["count"].as_u64(),
            suggested: data["suggestion"].is_string()
                || data["matchKinds"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|k| k != "pinyin")),
            preparing: data["preparingMatch"] == true,
            limited: data["limited"] == true,
            passive: data["passive"] == true,
            covered: data["scopeCovered"] != false,
            status: data["status"].as_str().unwrap_or_default().to_owned(),
            coverage: Arc::new(
                coverage::Coverage::deserialize(&data["coverage"]).unwrap_or_default(),
            ),
            version: data["version"].as_u64().unwrap_or(0),
            count_indexed: data["indexedCount"].as_u64().unwrap_or(0),
            active: true,
            building: data["building"] == true,
        }
    }
}
#[derive(Default)]
pub(super) struct SelectionChange {
    missing: BTreeSet<String>,
    expanded: bool,
}

impl SelectionChange {
    fn record(&mut self, before: &[String], rows: &[super::Row]) {
        if before.is_empty() {
            return;
        }
        let visible: std::collections::HashSet<_> = rows.iter().map(|r| r.path.as_str()).collect();
        self.missing.extend(
            before
                .iter()
                .filter(|path| !visible.contains(path.as_str()))
                .cloned(),
        );
    }
    pub(super) fn pending(&self) -> bool {
        !self.missing.is_empty()
    }
}

pub(super) struct Search {
    pub(super) change: SelectionChange,
    layout: FilterSpace,
    cancelled: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    pub(super) select_first: bool,
    locate_first: Option<bool>,
    last: Option<(String, Query)>,
    started_ms: u128,
    pub(super) query: Query,
    pub(super) page: Page,
    expanded: bool,
    advanced: bool,
    extra: Entity<InputState>,
    exclude: Entity<InputState>,
    range: Option<[Entity<InputState>; 4]>,
}

// The size available below the wrapped scope buttons varies by language,
// pane header, and window size. A temporary collapse must not change the
// normal preference or the active query.
#[derive(Default)]
struct FilterSpace {
    area: f32,
    header: f32,
    notice: f32,
    compact_open: bool,
}
pub(super) enum SearchRegion {
    Viewport,
    Header,
    SelectionNotice,
}
impl FilterSpace {
    fn budget(&self, row: f32, notice: bool) -> f32 {
        // Keep the stats, column headings, and at least one readable result.
        if self.area < 1. {
            return 288.;
        }
        (self.area - 32. - 30. - row - 4. - if notice { self.notice } else { 0. }).max(36.)
    }
    fn compact(&self, row: f32, notice: bool) -> bool {
        // A half row of chips isn't useful. Keep enough height for the
        // result list, even with long translations and wrapped controls.
        self.budget(row, notice) - self.header.max(40.) < 120.
    }
}

impl Page {
    fn outside_folder(&self, scope: &Scope) -> bool {
        *scope == Scope::Folder
            && self.active
            && !self.covered
            && !self.building
            && !self.preparing
            && self.coverage.scope_note().is_none()
    }
}
impl Search {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Browser>) -> Self {
        let extra = cx.new(|cx| InputState::new(w, cx).placeholder(t("扩展名", "Extensions")));
        let exclude = cx.new(|cx| InputState::new(w, cx).placeholder(t("排除词", "Exclude words")));
        for input in [&extra, &exclude] {
            cx.subscribe_in(input, w, |s, _, e: &InputEvent, w, cx| {
                if s.source != "search" {
                    return;
                }
                match e {
                    InputEvent::Change => {
                        s.query_edited(w, cx);
                    }
                    InputEvent::PressEnter { .. } => s.focus.focus(w, cx),
                    _ => (),
                }
            })
            .detach();
        }
        Self {
            change: Default::default(),
            layout: Default::default(),
            last: None,
            cancelled: None,
            select_first: false,
            locate_first: None,
            started_ms: 0,
            query: Query::default(),
            page: Page::default(),
            expanded: true,
            advanced: false,
            range: None,
            extra,
            exclude,
        }
    }
    fn ensure_range(&mut self, w: &mut Window, cx: &mut Context<Browser>) {
        if self.range.is_some() {
            return;
        }
        let fields = [
            t("开始日期 YYYY-MM-DD", "From YYYY-MM-DD"),
            t("结束日期 YYYY-MM-DD", "Through YYYY-MM-DD"),
            t("最小 MB", "Min MB"),
            t("最大 MB", "Max MB"),
        ]
        .map(|placeholder| {
            let input = cx.new(|cx| InputState::new(w, cx).placeholder(placeholder));
            cx.subscribe_in(&input, w, |s, _, event: &InputEvent, w, cx| {
                if s.source == "search" && matches!(event, InputEvent::Change) {
                    s.query_edited(w, cx);
                }
            })
            .detach();
            input
        });
        self.range = Some(fields);
    }
    pub(super) fn snapshot(&self, cx: &App) -> Query {
        let mut q = self.query.clone();
        q.extra = self.extra.read(cx).value().to_string();
        q.exclude = self.exclude.read(cx).value().to_string();
        if let Some(fields) = &self.range {
            for (slot, field) in q.range.iter_mut().zip(fields) {
                *slot = field.read(cx).value().to_string();
            }
        }
        q
    }
    pub(super) fn restore(&mut self, q: Query, w: &mut Window, cx: &mut Context<Browser>) {
        self.change = Default::default();
        self.advanced = !q.extra.is_empty() || !q.exclude.is_empty();
        if q.date == 7 || q.size == 7 {
            self.ensure_range(w, cx);
        }
        if let Some(fields) = &self.range {
            for (field, value) in fields.iter().zip(q.range.iter()) {
                field.update(cx, |f, cx| f.set_value(value.clone(), w, cx));
            }
        }
        self.extra
            .update(cx, |f, cx| f.set_value(q.extra.clone(), w, cx));
        self.exclude
            .update(cx, |f, cx| f.set_value(q.exclude.clone(), w, cx));
        self.page = Page::default();
        self.query = q;
    }
    pub(super) fn cancel_request(&mut self) {
        if let Some(old) = self.cancelled.take() {
            old.store(true, std::sync::atomic::Ordering::Release);
        }
        self.select_first = false;
        self.locate_first = None;
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.cancel_request();
    }
}
const TYPE_SYMBOLS: [(&str, u32, u32); 10] = [
    ("\u{e8a5}", 0x326abc, 0x8dbeff),
    ("\u{e80a}", 0x107341, 0x6cd5a3),
    ("\u{e7f4}", 0xb54322, 0xffa083),
    ("\u{ea90}", 0xc62b3a, 0xff8689),
    ("\u{e91b}", 0x087899, 0x83d2ff),
    ("\u{e714}", 0x7555bc, 0xb8a3fb),
    ("\u{e8d6}", 0xaa4089, 0xf799ce),
    ("\u{e7b8}", 0xa66317, 0xffc567),
    ("\u{e896}", 0x506989, 0xadc1e4),
    ("\u{e943}", 0x147566, 0x66ddc5),
];
fn chip(id: usize, name: &'static str, selected: bool, p: Palette) -> Stateful<Div> {
    let category = id / 32;
    let option = id % 32;
    div()
        .id(("filter", id))
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .px_2()
        .h(px(26.))
        .rounded_md()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(if category == 8 { p.dim } else { p.ink })
        .when(selected, |d| {
            d.bg(p.soft)
                .text_color(p.active)
                .font_weight(FontWeight::MEDIUM)
        })
        .hover(move |d| {
            d.bg(if selected { p.soft } else { p.over })
                .text_color(p.active)
        })
        .when(category == 0 || category == 6, |d| {
            let icon = match (category, option) {
                (0, 0) => "\u{e721}",
                (0, _) => "\u{e8b7}",
                _ => "\u{e71c}",
            };
            d.child(glyph(icon).text_size(px(13.)))
        })
        .when(category == 2, |d| {
            // Selected types keep the same icon lane, even when wrapping.
            let (icon, light, dark) = TYPE_SYMBOLS[option];
            d.child(
                glyph(if selected { "\u{e73e}" } else { icon })
                    .w(px(14.))
                    .text_size(px(13.))
                    .text_color(if selected {
                        p.active
                    } else {
                        rgb(if p.bg.l < 0.5 { dark } else { light }).into()
                    }),
            )
        })
        .when(!name.is_empty(), |d| d.child(name))
}
impl Browser {
    pub(super) fn search_measure(&self, part: SearchRegion, cx: &Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        canvas(
            move |bounds, window, cx| {
                let h = f32::from(bounds.size.height);
                let _ = owner.update(cx, |s, cx| {
                    let m = &mut s.search.layout;
                    let value = match part {
                        SearchRegion::Viewport => &mut m.area,
                        SearchRegion::Header => &mut m.header,
                        SearchRegion::SelectionNotice => &mut m.notice,
                    };
                    if (*value - h).abs() > 0.5 {
                        *value = h;
                        if !s
                            .search
                            .layout
                            .compact(s.requested_height(), s.search.change.pending())
                        {
                            s.search.layout.compact_open = false;
                        }
                        // A notification consumed during prepaint is not enough
                        // on a resize without a subsequent input event.
                        let entity = cx.weak_entity();
                        window.on_next_frame(move |_, cx| {
                            let _ = entity.update(cx, |_, cx| cx.notify());
                        });
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }
    pub(super) fn folder_filter_hint(&self, cx: &App) -> Option<String> {
        if self.session.mode != super::Mode::Browse
            || self.source != "search"
            || !self.search.page.outside_folder(&self.search.query.scope)
        {
            return None;
        }
        let shortcut = super::keys::label(cx, super::keys::Scope::Main, "Ctrl+K");
        if shortcut.is_empty() {
            Some(t("此目录不在索引范围。请回到目录，用右上角的筛选框查找本层文件名。","Outside the index. Return to this folder and use the filter to match names in this folder only.").to_owned())
        } else {
            Some(crate::i18n::fmt!(
                "此目录不在索引范围。回到目录后按 {}，仅筛选本层文件名，不含子目录。",
                "Outside the index. Return to this folder and press {} to filter names here, excluding subfolders.",
                shortcut
            ))
        }
    }
    pub(super) fn review_search_change(&mut self, cx: &mut Context<Self>) -> bool {
        if self.source != "search" || !self.search.change.pending() {
            return false;
        }
        self.search.change.expanded = true;
        cx.notify();
        true
    }
    pub(super) fn sort_results(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // Keep the actual paths and keyboard focus, even when a new query is
        // needed to sort the entire index rather than just this page.
        if !self.busy {
            self.session.reveal = self.operation_paths();
            self.restore_position = Some(super::selection::Position::capture(self));
        }
        self.search.query.offset = 0;
        self.reload(w, cx);
    }
    pub(super) fn search_change_notice(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        use super::view::{action, hint};
        let missing = &self.search.change.missing;
        let expanded = self.search.change.expanded;
        let review = if expanded {
            t("收起", "Collapse")
        } else {
            t("查看缺项", "Review missing")
        };
        let caption = crate::i18n::fmt!(
            "未保留 {} 项，当前选中 {} 项",
            "{} no longer selected · {} selected",
            missing.len(),
            self.selected.len()
        );
        let confirm = if self.selected.is_empty() {
            t("知道了", "Got it")
        } else {
            t("保留当前选择", "Keep current selection")
        };
        let mut box_ = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(p.soft)
            .px_2()
            .py_1()
            .gap_1()
            .text_size(px(12.));
        let buttons = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .child(
                action("review-missing", review, p, false)
                    .h(px(24.))
                    .px_2()
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.search.change.expanded = !s.search.change.expanded;
                        cx.stop_propagation();
                        cx.notify();
                    })),
            )
            .child(
                action("accept-selection", confirm, p, true)
                    .h(px(24.))
                    .px_2()
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.search.change = Default::default();
                        s.focus.focus(w, cx);
                        cx.stop_propagation();
                        cx.notify();
                    })),
            );
        box_ = box_.child(
            div()
                .flex()
                .gap_1()
                .when(self.pane_width < 480., |d| d.flex_col())
                .when(self.pane_width >= 480., |d| d.items_center())
                .child(
                    div()
                        .min_w_0()
                        .when(self.pane_width >= 480., |d| d.flex_1())
                        .text_color(p.ink)
                        .child(caption),
                )
                .child(buttons),
        );
        if expanded {
            box_ = box_.child(
                div()
                    .id("missing-targets")
                    .flex()
                    .flex_col()
                    .max_h(px(92.))
                    .overflow_y_scroll()
                    .children(missing.iter().enumerate().map(|(i, path)| {
                        div()
                            .id(("missing-target", i))
                            .flex_shrink_0()
                            .text_color(p.ink)
                            .truncate()
                            .text_ellipsis_middle()
                            .child(path.clone())
                            .tooltip(hint(path.clone(), ""))
                    })),
            );
        }
        box_.relative()
            .child(self.search_measure(SearchRegion::SelectionNotice, cx))
    }
    fn filter_click(&mut self, row: usize, col: usize, w: &mut Window, cx: &mut Context<Self>) {
        let q = &mut self.search.query;
        match row {
            0 => {
                let next = if col == 0 { Scope::All } else { Scope::Folder };
                self.choose_scope(next, w, cx);
                return;
            }
            1 => {
                q.kind = col;
                if col == 2 {
                    q.groups.clear();
                    q.size = 0;
                    self.search.extra.update(cx, |f, cx| f.set_value("", w, cx));
                }
            }
            2 => {
                if !q.groups.remove(&col) {
                    q.groups.insert(col);
                }
            }
            3 => q.date = col,
            4 => q.size = col,
            5 => q.pinyin = !q.pinyin,
            6 => {
                if self
                    .search
                    .layout
                    .compact(self.requested_height(), self.search.change.pending())
                {
                    self.search.layout.compact_open = !self.search.layout.compact_open;
                } else {
                    self.search.expanded = !self.search.expanded;
                }
                cx.notify();
                return;
            }
            7 => {
                self.search.advanced = !self.search.advanced;
                cx.notify();
                return;
            }
            8 => self.search.restore(Query::default(), w, cx),
            9 => {
                q.offset = if col == 0 {
                    q.offset.saturating_sub(LIMIT)
                } else {
                    (q.offset + LIMIT).min(10_000_000)
                };
                // A page action targets the result list. Let Home, End and
                // arrows move through it even when the query field had focus.
                self.focus.focus(w, cx);
                self.search.change = Default::default();
                self.reload(w, cx);
                return;
            }
            10 => {
                self.locate_result(w, cx);
                return;
            }
            11 => {
                if !self.search.page.building
                    && let Some(index) = self.index.get()
                {
                    // This command only signals the existing writer.
                    if let Err(err) = index.request(&json!({"action":"rebuild"})) {
                        self.error = err;
                        cx.notify();
                        return;
                    }
                    self.refresh_preserving(w, cx);
                }
                return;
            }
            12 => {
                q.order = None;
                self.sort_results(w, cx);
                return;
            }
            _ => return,
        }
        self.search.change = Default::default();
        self.search.query.offset = 0;
        if col == 7 && matches!(row, 3 | 4) {
            self.search.ensure_range(w, cx);
        }
        self.reload(w, cx);
    }
    pub(super) fn search_controls(
        &self,
        roots: &[String],
        location_warning: Option<&'static str>,
        p: Palette,
        _w: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let q = self.search.snapshot(cx);
        let page = &self.search.page;
        let room = &self.search.layout;
        let budget = room.budget(self.requested_height(), self.search.change.pending());
        let compact = room.compact(self.requested_height(), self.search.change.pending());
        let expanded = if compact {
            room.compact_open
        } else {
            self.search.expanded
        };
        let button = |row: usize, col: usize, text: &'static str, active: bool| {
            chip(row * 32 + col, text, active, p).on_click(cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                s.filter_click(row, col, w, cx);
            }))
        };
        let condensed = self.pane_width < 402.;
        let all = t("全盘", "All drives");
        let here = t("当前目录及子目录", "Current folder and subfolders");
        let filter_label = t("筛选", "Filters");
        let count = q.count() + usize::from(condensed && q.pinyin);
        let icon_only = self.pane_width < 200. || (count > 0 && self.pane_width < 245.);
        let choices = |d: Div| {
            d.child(button(1, 0, t("全部", "All"), q.kind == 0))
                .child(button(1, 1, t("文件", "Files"), q.kind == 1))
                .child(button(1, 2, t("文件夹", "Folders"), q.kind == 2))
                .child(button(5, 0, t("拼音", "Pinyin"), q.pinyin))
        };
        let first = div()
            .relative()
            .child(self.search_measure(SearchRegion::Header, cx))
            .flex_shrink_0()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .when(condensed, |d| d.px_2())
            .bg(p.bg)
            // A stable border also avoids crossing the auto-collapse
            // threshold repeatedly when the pane fits to the pixel.
            .border_b_1()
            .border_color(if expanded { p.divider } else { p.bg })
            .child(
                button(
                    0,
                    0,
                    if condensed { "" } else { all },
                    q.scope == Scope::All,
                )
                .aria_label(all)
                .when(condensed, |d| d.px_1p5())
                .tooltip(super::view::hint(
                    t("搜索所有已索引的位置", "Search all indexed locations"),
                    "",
                )),
            )
            .child(
                button(
                    0,
                    1,
                    if condensed { "" } else { here },
                    q.scope == Scope::Folder,
                )
                .aria_label(here)
                .when(condensed, |d| d.px_1p5())
                .tooltip(super::view::hint(
                    format!("{here}\n{}", self.session.path),
                    "",
                )),
            )
            .when(!condensed, |row| {
                choices(row.child(div().w(px(1.)).h(px(16.)).mx_1().bg(p.edge)))
            })
            .child(div().flex_1())
            .child(
                button(
                    6,
                    0,
                    if icon_only { "" } else { filter_label },
                    expanded || count > 0,
                )
                .aria_label(filter_label)
                .when(condensed, |d| d.px_1p5().gap_1())
                .when(icon_only, |d| {
                    d.tooltip(super::view::hint(filter_label, ""))
                })
                .when(count > 0, |d| {
                    d.child(div().text_size(px(11.)).child(count.to_string()))
                })
                .child(glyph(if expanded { "\u{e70e}" } else { "\u{e70d}" }).text_size(px(10.))),
            )
            .when(!condensed, |row| {
                row.child(button(8, 0, t("重置", "Reset"), false))
            })
            .child(
                icon_button("end-search", "\u{e711}", p)
                    .tooltip(crate::native_picker::view::hint(
                        t("关闭搜索", "Close search"),
                        "Alt+←",
                    ))
                    .on_click(cx.listener(|s, _, w, cx| {
                        cx.stop_propagation();
                        s.history(true, w, cx);
                    })),
            );
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .id("search-options")
            .max_h(px(budget))
            .overflow_y_scroll()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(first);
        if expanded {
            // Keep wrapped choices aligned with their first choice. Stack the
            // label only when the pane cannot fit a separate label column.
            let stacked = self.pane_width < 370.;
            let label_width = 76.;
            let stack_fields = self.pane_width < 450.;
            let input_row = || {
                div()
                    .flex()
                    .gap_2()
                    .flex_none()
                    .when(!stacked, |d| d.ml(px(label_width)))
                    .when(stack_fields, |d| d.flex_col())
            };
            let input_slot = || {
                div()
                    .min_w_0()
                    .when(stack_fields, |d| d.w_full().flex_none())
                    .when(!stack_fields, |d| d.flex_1())
            };
            let mut group = div()
                .id("search-groups")
                .flex()
                .flex_col()
                .px_3()
                .py_2()
                .gap_1p5()
                .flex_shrink_0()
                .max_h(px((budget - room.header.max(40.) - 2.).clamp(64., 224.)))
                .overflow_y_scroll();
            if condensed {
                group = group.child(
                    choices(div().flex().flex_none().flex_wrap().items_center().gap_1())
                        .child(button(8, 0, t("重置", "Reset"), false)),
                );
            }
            if let Some(row) = self.drive_strip(roots, p, stacked, label_width, cx) {
                group = group.child(row);
            }
            for (category, title, choices) in [
                (2, t("文件类型", "File type"), types().to_vec()),
                (3, t("修改时间", "Modified"), dates().to_vec()),
                (4, t("文件大小", "File size"), sizes().to_vec()),
            ] {
                if q.kind == 2 && category != 3 {
                    continue;
                }
                let mut choices_row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .when(!stacked, |d| d.flex_1());
                for (idx, name) in choices.into_iter().enumerate() {
                    let selected = match category {
                        2 => q.groups.contains(&idx),
                        3 => q.date == idx,
                        _ => q.size == idx,
                    };
                    choices_row = choices_row.child(button(category, idx, name, selected));
                }
                if category == 3 || category == 4 {
                    choices_row = choices_row.child(button(
                        category,
                        7,
                        t("自定义", "Custom"),
                        if category == 3 {
                            q.date == 7
                        } else {
                            q.size == 7
                        },
                    ));
                }
                if category == 3 {
                    choices_row = choices_row.child(button(
                        7,
                        0,
                        t("更多条件", "More filters"),
                        self.search.advanced,
                    ));
                }
                let line = div()
                    .flex()
                    .flex_none()
                    .min_w_0()
                    .when(stacked, |d| d.flex_col().gap_1())
                    .child(
                        div()
                            .pl_1()
                            .flex_none()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(p.dim)
                            .when(!stacked, |d| d.w(px(label_width)).pt_1())
                            .child(title),
                    )
                    .child(choices_row);
                group = group.child(line);
                if let Some(fields) = &self.search.range
                    && ((category == 3 && q.date == 7) || (category == 4 && q.size == 7))
                {
                    let start = if category == 3 { 0 } else { 2 };
                    group = group.child(
                        input_row()
                            .items_center()
                            .max_w(px(520.))
                            .child(input_slot().child(field(Input::new(&fields[start]), p)))
                            .when(!stack_fields, |d| {
                                d.child(div().text_color(p.dim).child("–"))
                            })
                            .child(input_slot().child(field(Input::new(&fields[start + 1]), p)))
                            .when(category == 4 && !stack_fields, |d| {
                                d.child(div().text_size(px(12.)).text_color(p.dim).child("MB"))
                            }),
                    );
                }
            }
            if self.search.advanced {
                group = group.child(
                    input_row()
                        .py_1()
                        .when(q.kind != 2, |d| {
                            d.child(input_slot().child(field(Input::new(&self.search.extra), p)))
                        })
                        .child(input_slot().child(field(Input::new(&self.search.exclude), p))),
                );
            }
            panel = panel.child(group);
        }
        let mut out = div().flex().flex_col().flex_shrink_0().child(panel);
        let info = page.status.clone();
        let icon = |id: &'static str,
                    symbol: &'static str,
                    label: &'static str,
                    key: &'static str,
                    row,
                    col| {
            icon_button(id, symbol, p)
                .h(px(26.))
                .tooltip(crate::native_picker::view::hint(label, key))
                .on_click(cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    s.filter_click(row, col, w, cx)
                }))
        };
        let narrow = self.pane_width < 580.;
        let mut stats = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_shrink_0()
            .px_3()
            .h(px(32.))
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(p.dim)
            .border_b_1()
            .border_color(p.divider);
        let live = page.active && !self.busy;
        if !expanded && let Some(scope) = self.drive_summary(p, cx) {
            stats = stats.child(scope);
        }
        if live && page.suggested {
            stats = stats.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(p.active)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if page.limited {
                        t("部分模糊结果", "Partial fuzzy results")
                    } else {
                        t("模糊搜索结果", "Approximate matches")
                    }),
            );
        }
        if live {
            let count = page.count.map_or_else(|| "…".to_owned(), |n| n.to_string());
            let label = if self.rows.is_empty() {
                format!("0 {}", t("项", "items"))
            } else if q.offset > 0 || page.more {
                format!(
                    "{}–{} / {}",
                    q.offset + 1,
                    q.offset + self.rows.len(),
                    count
                )
            } else {
                super::view::item_count(self.rows.len())
            };
            stats = stats.child(div().min_w_0().truncate().text_color(p.ink).child(label));
            if !narrow {
                stats = stats.child(
                    div()
                        .px_1()
                        .text_color(p.dim)
                        .child(format!("· {} ms", self.search.started_ms)),
                );
            }
        }
        let note = if let Some(message) = location_warning {
            message.to_owned()
        } else if self.busy && page.active {
            t("搜索中…", "Searching…").to_string()
        } else if page.preparing {
            t("正在准备拼音索引", "Preparing the pinyin index").to_string()
        } else if let Some(reason) = page.coverage.scope_note() {
            reason.to_owned()
        } else if !page.covered && page.active && !page.building {
            t(
                "当前目录不在索引范围内。",
                "This folder is outside the index.",
            )
            .to_string()
        } else {
            info.clone()
        };
        let info = if note != info && !info.is_empty() {
            format!("{note}\n{info}")
        } else {
            note.clone()
        };
        stats = stats.child(
            div()
                .id("index-summary")
                .min_w_0()
                .flex_1()
                .px_1()
                .truncate()
                .when(page.building, |d| d.text_color(p.active))
                .when(location_warning.is_some(), |d| d.text_color(p.warning))
                .child(note)
                .tooltip(move |w, cx| Tooltip::new(info.clone()).build(w, cx)),
        );
        let compact_badge = narrow
            || (self.pane_width < 800.
                && (page.suggested || page.more || q.offset > 0 || !expanded));
        if let Some(badge) = self.coverage_badge(p, compact_badge, cx) {
            stats = stats.child(badge);
        }
        if q.order.is_some() && !narrow {
            stats = stats.child(icon(
                "reset-sort",
                "\u{e8cb}",
                t("恢复默认结果顺序", "Restore default result order"),
                "",
                12,
                0,
            ));
        }
        if self.selected.len() == 1 && !self.busy {
            stats = stats.child(icon(
                "locate-hit",
                "\u{e8da}",
                t("打开所在位置", "Open file location"),
                "Ctrl+Enter",
                10,
                0,
            ));
        }
        if !page.building
            && !page.passive
            && !self.busy
            && self.index.get().is_some()
            && !narrow
            && !page.outside_folder(&q.scope)
            && location_warning.is_none()
        {
            stats = stats.child(icon(
                "check-index",
                "\u{e895}",
                t("重新核对本机索引", "Recheck local index"),
                "",
                11,
                0,
            ));
        }
        if live && (q.offset > 0 || page.more) {
            if q.offset > 0 {
                stats = stats.child(icon(
                    "prev-results",
                    "\u{e76b}",
                    t("上一页", "Previous page"),
                    "Alt+PageUp",
                    9,
                    0,
                ));
            }
            let page_number = q.offset / LIMIT + 1;
            stats = stats.child(div().flex_none().text_color(p.ink).child(
                if let Some(n) = page.count {
                    format!("{page_number}/{}", n.div_ceil(LIMIT as u64).max(1))
                } else {
                    page_number.to_string()
                },
            ));
            if page.more {
                stats = stats.child(icon(
                    "next-results",
                    "\u{e76c}",
                    t("下一页", "Next page"),
                    "Alt+PageDown",
                    9,
                    1,
                ));
            }
        }
        out = out.child(stats);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{MIB, Query, time_range};
    use serde_json::json;
    #[test]
    fn only_uncovered_folder_scope_offers_current_level_filtering() {
        let mut page = super::Page {
            active: true,
            ..Default::default()
        };
        let folder = super::Scope::Folder;
        assert!(page.outside_folder(&folder));
        assert!(!page.outside_folder(&super::Scope::All));
        page.building = true;
        assert!(!page.outside_folder(&folder));
        page.building = false;
        page.preparing = true;
        assert!(!page.outside_folder(&folder));
        page.preparing = false;
        page.covered = true;
        assert!(!page.outside_folder(&folder));
        page.covered = false;
        page.active = false;
        assert!(!page.outside_folder(&folder));
    }
    #[test]
    fn search_selection_review_keeps_exact_paths_until_acknowledged() {
        let paths: Vec<_> = (0..500).map(|n| format!("C:\\file-{n}")).collect();
        let mut rows: Vec<_> = paths
            .iter()
            .rev()
            .cloned()
            .map(super::super::Row::folder)
            .collect();
        let mut change = super::SelectionChange::default();
        change.record(&paths, &rows);
        assert!(!change.pending());
        rows.truncate(495);
        change.record(&paths, &rows);
        assert_eq!(change.missing.len(), 5);
        assert!(paths[..5].iter().all(|name| change.missing.contains(name)));
        change.record(&paths, &rows);
        assert_eq!(change.missing.len(), 5);
    }
    #[test]
    fn only_late_fallback_is_allowed_and_all_match_kinds_are_labeled() {
        assert_eq!(
            Query::default()
                .request("zzzzz", "", false)
                .unwrap()
                .unwrap()["fuzzyFallback"],
            false
        );
        for value in [
            json!({"matchKinds":["subsequence"]}),
            json!({"suggestion":"bandizip","matchKinds":["similar"]}),
        ] {
            assert!(super::Page::read(&value).suggested);
        }
        assert!(!super::Page::read(&json!({"matchKinds":["pinyin"]})).suggested);
    }
    #[test]
    fn inclusive_custom_intervals_reject_invalid_combinations() {
        let mut q = Query {
            date: 7,
            size: 7,
            range: [
                "2024-02-29".into(),
                "2024-02-29".into(),
                "0.5".into(),
                "1".into(),
            ],
            ..Default::default()
        };
        let value = q.request("", r"C:\", false).unwrap().unwrap();
        assert_eq!(value["filters"]["minBytes"], MIB / 2);
        assert_eq!(value["filters"]["maxBytes"], MIB);
        assert!(
            value["filters"]["modifiedFrom"].as_i64() < value["filters"]["modifiedBefore"].as_i64()
        );
        q.range[1] = "2024-02-28".into();
        assert!(q.request("a", "", false).is_err());
        q.range[1] = "2024-02-30".into();
        assert!(q.request("a", "", false).is_err());
        q.range[1] = String::new();
        q.range[2] = "nan".into();
        assert!(q.request("a", "", false).is_err());
    }
    #[test]
    fn filters_are_sent_together_before_paging() {
        let mut q = Query {
            size: 3,
            scope: super::Scope::Folder,
            exclude: "draft,tmp".into(),
            extra: "*.log; PDF".into(),
            offset: 500,
            ..Default::default()
        };
        q.groups.extend([3, 4]);
        let v = q.request("", r"C:\工作", false).unwrap().unwrap();
        assert_eq!(v["offset"], 500);
        assert_eq!(v["scope"], r"C:\工作");
        assert_eq!(v["filters"]["minBytes"], MIB);
        assert_eq!(v["filters"]["maxBytes"], 10 * MIB - 1);
        assert_eq!(v["filters"]["excludeWords"][1], "tmp");
        let types = v["filters"]["extensions"].as_array().unwrap();
        assert!(types.iter().any(|x| x == "png"));
        assert_eq!(types.iter().filter(|x| *x == "pdf").count(), 1);
    }
    #[test]
    fn no_unfiltered_enumeration_or_inverted_date_ranges() {
        let mut q = Query::default();
        assert!(q.request("", "", false).unwrap().is_none());
        q.extra = "a/b".into();
        assert!(q.request("", "", false).is_err());
        for i in 1..=6 {
            let (a, b) = time_range(i).unwrap();
            assert!(a < b);
        }
        assert_eq!(time_range(1).unwrap().0, time_range(2).unwrap().1);
    }
}
