//! Weather is a content variant of a board. It has no file rows, file paths
//! or drop destinations. Coordinates are native DIB pixels at monitor DPI.
use super::*;
use crate::weather::{Hour, PROVIDER, Report, schedule::Slot};

const SUN: u32 = 0xffffcf63;
const WATER: u32 = 0xff8ad5ff;
const MOON: u32 = 0xffc4d3ff;
const CLOUD: u32 = 0xffdfe9f5;
const SHADE: u32 = 0xffadbed3;

fn summary(h: &Hour) -> &'static str {
    match h.code {
        0 if h.day => t("晴", "Sunny"),
        0 => t("晴", "Clear sky"),
        1 => t("少云", "Mostly clear"),
        2 => t("多云", "Partly cloudy"),
        3 => t("阴", "Overcast"),
        45 | 48 => t("雾", "Fog"),
        51..=55 => t("毛毛雨", "Drizzle"),
        56 | 57 | 66 | 67 => t("冻雨", "Freezing rain"),
        61 => t("小雨", "Light rain"),
        63 => t("中雨", "Rain"),
        65 => t("大雨", "Heavy rain"),
        71 | 77 => t("小雪", "Light snow"),
        73 => t("中雪", "Snow"),
        75 => t("大雪", "Heavy snow"),
        80..=82 => t("阵雨", "Showers"),
        85 | 86 => t("阵雪", "Snow showers"),
        95 => t("雷雨", "Thunderstorm"),
        96 | 99 => t("雷雨伴冰雹", "Storm with hail"),
        _ => t("天气", "Weather"),
    }
}

fn clock(time: u64) -> String {
    format!("{:02}:{:02}", (time / 3600) % 24, (time / 60) % 60)
}
fn weekday(time: u64) -> &'static str {
    match (time / 86400 + 4) % 7 {
        0 => t("周日", "Sun"),
        1 => t("周一", "Mon"),
        2 => t("周二", "Tue"),
        3 => t("周三", "Wed"),
        4 => t("周四", "Thu"),
        5 => t("周五", "Fri"),
        _ => t("周六", "Sat"),
    }
}
fn when(report: &Report, old: bool) -> String {
    let time = report.local(report.current.time);
    if old {
        format!("{}  {} {}", t("缓存", "Cached"), weekday(time), clock(time))
    } else {
        let time = clock(time);
        crate::i18n::fmt!("数据时间 {time}","As of {time}";time)
    }
}

// Draw the same sky at all densities. One small vector mask for crescents,
// rounded sun rays, cloud silhouettes and precipitation. No icon fetches,
// font-dependent emoji, ticking animations or full-surface repaints.
fn sky(p: &mut Painter, cell: Rect, code: u8, day: bool) {
    let edge = cell.w.min(cell.h);
    if edge <= 0 {
        return;
    }
    let dx = cell.x + (cell.w - edge) / 2;
    let dy = cell.y + (cell.h - edge) / 2;
    let s = |n: i32| (n * edge + 32) / 64;
    let mut shape = |x: i32, y: i32, w: i32, h: i32, col: u32| {
        let w = s(w).max(1);
        let h = s(h).max(1);
        p.round(dx + s(x), dy + s(y), w, h, (w.min(h) + 1) / 2, col);
    };
    let clear = code == 0;
    if code < 3 || matches!(code, 80..=82 | 85 | 86) {
        let (cx, cy, r) = if clear { (32, 32, 17) } else { (40, 21, 12) };
        if day {
            shape(cx - r, cy - r, 2 * r, 2 * r, SUN);
            for (a, b) in [
                (1, 0),
                (0, 1),
                (-1, 0),
                (0, -1),
                (1, 1),
                (-1, 1),
                (1, -1),
                (-1, -1),
            ] {
                let distance = if a * b != 0 { (r + 8) * 7 / 10 } else { r + 8 };
                let (w, h) = if a * b != 0 {
                    (5, 5)
                } else if a == 0 {
                    (4, 8)
                } else {
                    (8, 4)
                };
                shape(
                    cx + a * distance - w / 2,
                    cy + b * distance - h / 2,
                    w,
                    h,
                    SUN,
                );
            }
        } else {
            for row in 0..edge {
                let y = (row as f32 + 0.5) * 64. / edge as f32 - (cy + 1) as f32;
                let radius = r as f32 * 1.27;
                let d = radius * radius - y * y;
                if d <= 0. {
                    continue;
                }
                let start = cx as f32 - d.sqrt();
                let right = cx as f32 + d.sqrt();
                let carve = (radius * 0.93).powi(2) - (y + radius * 0.4).powi(2);
                let stop = if carve <= 0. {
                    right
                } else {
                    right.min(cx as f32 + radius * 0.53 - carve.sqrt())
                };
                let left = (start * edge as f32 / 64.).round() as i32;
                let width = (stop * edge as f32 / 64.).round() as i32 - left;
                if width > 0 {
                    p.round(dx + left, dy + row, width, 1, 0, MOON)
                }
            }
            let x = dx + s(cx + r / 2);
            let y = dy + s(cy - r / 3);
            p.round(x - s(5), y - s(1), s(10), s(2).max(1), 1, MOON);
            p.round(x - s(1), y - s(5), s(2).max(1), s(10), 1, MOON);
        }
    }
    if clear {
        return;
    }
    let mut shape = |x: i32, y: i32, w: i32, h: i32, col: u32| {
        let w = s(w).max(1);
        let h = s(h).max(1);
        p.round(dx + s(x), dy + s(y), w, h, (w.min(h) + 1) / 2, col);
    };
    let rain = code >= 51;
    let fog = matches!(code, 45 | 48);
    let bottom = if rain || fog { 42 } else { 51 };
    if code == 3 || code >= 90 {
        shape(26, bottom - 40, 27, 27, SHADE);
        shape(15, bottom - 29, 47, 20, SHADE);
    }
    shape(13, bottom - 33, 30, 30, CLOUD);
    shape(32, bottom - 26, 23, 23, CLOUD);
    shape(4, bottom - 21, 55, 21, CLOUD);
    if fog {
        shape(10, 47, 45, 4, SHADE);
        shape(17, 56, 37, 4, SHADE);
    } else if rain {
        let snow = matches!(code, 71..=77 | 85 | 86);
        for x in [16, 30, 44] {
            if code >= 90 && x == 30 {
                shape(30, 39, 6, 12, SUN);
                shape(26, 48, 10, 5, SUN);
                shape(26, 50, 5, 10, SUN);
            } else if snow {
                shape(x, 47, 6, 6, INK);
                shape(x - 3, 56, 4, 4, MOON)
            } else {
                shape(x, 46, 5, if x == 30 { 15 } else { 10 }, WATER);
            }
        }
    }
}

impl Board<'_> {
    fn weather_header(&mut self, spec: &Value, slot: Option<&Slot>, height: i32, folded: bool) {
        let d = self.d;
        let dim = d.px(29);
        let side = d.px(12);
        let mut right = self.bounds.w - d.px(6);
        let popup = spec["temporary"] == true;
        let active = spec["autoFold"] == true;
        let waiting = slot.is_some_and(|v| v.busy);
        for (key, icon, active) in [
            if popup {
                ("close", "\u{e711}", false)
            } else {
                ("more", "\u{e712}", false)
            },
            ("fold", if active { "\u{e718}" } else { "\u{e70e}" }, active),
            ("refresh", "\u{e72c}", false),
        ] {
            if (popup && key == "fold") || (folded && key == "refresh") {
                continue;
            }
            right -= dim;
            let r = rect(right, (height - dim) / 2, dim, dim);
            if waiting && key == "refresh" {
                self.glyph(r, 14, SUB, "\u{e895}")
            } else {
                self.tool(r, key, icon, 14, active)
            }
            right -= d.px(2);
        }
        let place = &spec["place"];
        let name = text(place, "name");
        let report = slot.and_then(|s| s.report.as_ref());
        let old = slot.is_some_and(|s| s.stale);
        let mut start = side;
        let mut max = right - side;
        if folded {
            if let Some(r) = report {
                sky(
                    &mut self.p,
                    rect(start, 0, d.px(25), height),
                    r.current.code,
                    r.current.day,
                );
                start += d.px(33);
                let source = Hit::Tool(self.id.to_owned(), "source");
                self.mark(
                    rect(side - d.px(3), d.px(3), d.px(31), height - d.px(6)),
                    source,
                );
                let temp = format!("{}°", r.current.temp);
                let text = if old {
                    t("缓存", "Cached")
                } else {
                    summary(&r.current)
                };
                let tw = self.p.measure(&temp, d.px(16), true) + d.px(10);
                let cw = self.p.measure(text, d.px(12), false).min(d.px(84));
                max = right - tw - cw - d.px(16);
                self.label(
                    rect(max + d.px(9), 0, tw, height),
                    16,
                    INK,
                    &temp,
                    true,
                    false,
                );
                self.label(
                    rect(max + d.px(9) + tw, 0, cw, height),
                    12,
                    if old { SUN } else { SUB },
                    text,
                    false,
                    false,
                );
            } else {
                let label = if slot.is_some_and(|v| v.error.is_some() && !v.busy && !v.retrying()) {
                    t("暂不可用", "Unavailable")
                } else {
                    t("更新中…", "Updating…")
                };
                let w = self.p.measure(label, d.px(12), false) + side;
                max = right - w - side;
                self.label(rect(max + side, 0, w, height), 12, SUB, label, false, false);
            }
        } else {
            self.glyph(rect(start, 0, d.px(18), height), 15, MINT, "\u{e81d}");
            start += d.px(23);
        }
        let name_w = (self.p.measure(name, d.px(14), true) + d.px(4)).min((max - start).max(1));
        self.label(rect(start, 0, name_w, height), 14, INK, name, true, false);
        if folded && report.is_some() {
            let source = PROVIDER.name();
            let x = start + name_w + d.px(6);
            let w = self.p.measure(source, d.px(11), false) + d.px(4);
            if x + w + d.px(8) <= max {
                let hit = Hit::Tool(self.id.to_owned(), "source");
                let r = rect(x, 0, w, height);
                self.label(
                    r,
                    11,
                    if self.hover == Some(&hit) { MINT } else { SUB },
                    source,
                    false,
                    false,
                );
                self.mark(r, hit);
            }
        }
        if !folded && !popup {
            let area = text(place, "area");
            let end = start + name_w + d.px(6);
            self.label(
                rect(end, 0, right - end - side, height),
                12,
                SUB,
                area,
                false,
                false,
            );
            let r = rect(side - d.px(4), d.px(5), d.px(25), height - d.px(10));
            let hit = Hit::Tool(self.id.to_owned(), "location");
            if self.hover == Some(&hit) {
                self.box_fill(r, 6, HOVER)
            }
            self.mark(r, hit);
        }
    }

    fn weather_now(&mut self, report: &Report, r: Rect, stale: bool) {
        let d = self.d;
        let small = r.h < d.px(90) || r.w < d.px(300);
        let icon = if small { d.px(42) } else { d.px(58) };
        let current = &report.current;
        let pad = d.px(12);
        let value = format!("{}°", current.temp);
        let font = if small { 33 } else { 42 };
        let w = self.p.measure(&value, d.px(font), true) + d.px(4);
        let level = r.y + (r.h - d.px(48)) / 2;
        sky(
            &mut self.p,
            rect(r.x, r.y, icon, r.h),
            current.code,
            current.day,
        );
        let x = r.x + icon + d.px(10);
        self.label(
            rect(x, r.y - d.px(2), w, r.h),
            font,
            INK,
            &value,
            true,
            false,
        );
        let mut x = x + w;
        if r.w >= d.px(332) && w < d.px(92) {
            self.label(
                rect(x - d.px(3), level + d.px(1), d.px(19), d.px(24)),
                16,
                SUB,
                "C",
                true,
                false,
            );
            x += d.px(15);
        }
        let x = x + pad;
        let width = r.x + r.w - x;
        let line = d.px(23);
        let name = summary(current);
        let low_high = report
            .days
            .iter()
            .find(|v| report.local(v.time) / 86400 == report.local(current.time) / 86400)
            .map(|day| format!("↑ {}°   ↓ {}°", day.high, day.low))
            .unwrap_or_default();
        let name_w = self.p.measure(name, d.px(15), true) + d.px(9);
        let max_w = self.p.measure(&low_high, d.px(13), false);
        let wrap = name_w + max_w > width;
        self.label(rect(x, level, width, line), 15, INK, name, true, false);
        if !wrap {
            self.label(
                rect(x + name_w, level, width - name_w, line),
                13,
                SUB,
                &low_high,
                false,
                false,
            );
        }
        let mut details = Vec::new();
        if wrap {
            details.push(low_high)
        }
        if let Some(temp) = report.feels {
            details.push(crate::i18n::fmt!("体感 {temp}°","Feels like {temp}°";temp))
        }
        if let Some(n) = report.humidity {
            details.push(crate::i18n::fmt!("湿度 {n}%","Humidity {n}%";n))
        }
        let mut text = details.first().cloned().unwrap_or_default();
        for part in details.iter().skip(1) {
            let next = format!("{text}   {part}");
            if self.p.measure(&next, d.px(12), false) > width {
                break;
            }
            text = next;
        }
        if stale {
            text = t("上次的天气数据", "Last available forecast").into()
        }
        self.label(
            rect(x, level + line + d.px(2), width, line),
            12,
            if stale { SUN } else { SUB },
            &text,
            false,
            false,
        );
    }
    fn period_buttons(&mut self, r: Rect, daily: bool, report: &Report, page: usize, split: bool) {
        let d = self.d;
        let mut x = r.x;
        for (key, name, selected) in [
            ("hourly", t("逐小时", "Hourly"), !daily),
            ("daily", t("7 天", "7 days"), daily),
        ] {
            if split && !selected {
                continue;
            }
            let width = self.p.measure(name, d.px(12), true) + d.px(20);
            if split {
                self.label(rect(x, r.y, width, r.h), 12, INK, name, true, false);
                x += width;
                continue;
            }
            let b = rect(x, r.y, width, r.h);
            let hit = Hit::Tool(self.id.to_owned(), key);
            if selected || self.hover == Some(&hit) {
                self.box_fill(b, 6, if selected { SELECT } else { HOVER })
            }
            self.label(
                b,
                12,
                if selected { MINT } else { SUB },
                name,
                selected,
                true,
            );
            self.mark(b, hit);
            x += width + d.px(4);
        }
        let mut right = r.x + r.w;
        let pages = report.hours.len().div_ceil(6);
        if !daily && pages > 1 {
            let label = format!("{} / {pages}", page + 1);
            let size = d.px(24);
            let gap = self.p.measure(&label, d.px(11), false) + d.px(10);
            for (name, icon, enabled) in [
                ("weather-next", "\u{e76c}", page + 1 < pages),
                ("weather-prev", "\u{e76b}", page > 0),
            ] {
                right -= size;
                let target = rect(right, r.y, size, r.h);
                if enabled {
                    self.tool(target, name, icon, 11, false);
                } else {
                    self.glyph(target, 11, HAIRLINE, icon);
                }
                if name == "weather-next" {
                    right -= gap;
                    self.label(rect(right, r.y, gap, r.h), 11, SUB, &label, false, true);
                }
            }
            right -= d.px(9);
        }
        let rain = t("降水概率", "Precipitation");
        let tw = self.p.measure(rain, d.px(11), false);
        if tw <= right - x {
            self.label(rect(right - tw, r.y, tw, r.h), 11, SUB, rain, false, false)
        }
    }
    fn forecast(&mut self, r: Rect, report: &Report, daily: bool, page: usize, old: bool) {
        let d = self.d;
        let hours = &report.hours[(6 * page).min(report.hours.len())..];
        let count = if daily {
            report.days.len()
        } else {
            hours.len().min(6)
        };
        if count == 0 {
            return;
        }
        let lines = if daily { 4 } else { 3 };
        let h = d.px(if r.h >= d.px(103) {
            18
        } else if r.h >= d.px(84) {
            16
        } else {
            14
        });
        let gap = if r.h >= d.px(108) { d.px(5) } else { 0 };
        let edge = (r.h - lines * h - 2 * gap).clamp(d.px(14), d.px(33));
        let y = r.y + (r.h - (lines * h + edge + gap * 2)) / 2;
        let cell = |i: usize| r.x + (r.w as i64 * i as i64 / count as i64) as i32;
        let first = report.local(report.current.time) / 86400;
        for i in 0..count {
            let (label, temperature, code, day, rain, low) = if daily {
                let v = &report.days[i];
                let time = report.local(v.time);
                let label = if !old && time / 86400 == first {
                    t("今天", "Today")
                } else {
                    weekday(time)
                };
                (label.to_string(), v.high, v.code, true, v.rain, Some(v.low))
            } else {
                let v = &hours[i];
                (
                    clock(report.local(v.time)),
                    v.temp,
                    v.code,
                    v.day,
                    v.rain,
                    None,
                )
            };
            let x = cell(i);
            let w = cell(i + 1) - x;
            self.label(rect(x, y, w, h), 11, SUB, &label, false, true);
            sky(&mut self.p, rect(x, y + h + gap, w, edge), code, day);
            let base = y + h + edge + 2 * gap;
            self.label(
                rect(x, base, w, h),
                13,
                INK,
                &format!("{temperature}°"),
                true,
                true,
            );
            if let Some(low) = low {
                self.label(
                    rect(x, base + h, w, h),
                    11,
                    SUB,
                    &format!("{low}°"),
                    false,
                    true,
                );
            }
            let rain_label = rain.map_or_else(|| "—".to_owned(), |n| format!("{n}%"));
            self.label(
                rect(x, base + if daily { 2 * h } else { h }, w, h),
                11,
                if rain.is_some_and(|p| p >= 40) {
                    WATER
                } else {
                    SUB
                },
                &rain_label,
                false,
                true,
            );
        }
    }
    fn source_and_time(&mut self, slot: Option<&Slot>, y: i32) {
        let d = self.d;
        let height = d.px(28);
        let side = d.px(16);
        let value = if let Some(s) = slot
            && let Some(r) = s.report.as_ref()
        {
            if s.busy {
                t("更新中…", "Updating…").into()
            } else {
                when(r, s.stale)
            }
        } else {
            t("天气", "Weather").to_string()
        };
        let name = PROVIDER.name();
        let width = self.p.measure(name, d.px(11), false) + d.px(18);
        let r = rect(self.bounds.w - width - d.px(20), y, width, height);
        let value = if let Some(wind) = slot.and_then(|s| s.report.as_ref()?.wind) {
            let wind = format!("{wind:.1}");
            let wind = crate::i18n::fmt!("风速 {wind} m/s","Wind {wind} m/s";wind);
            let both = format!("{value}     {wind}");
            if self.p.measure(&both, d.px(11), false) < r.x - 2 * side {
                both
            } else {
                value
            }
        } else {
            value
        };
        let hit = Hit::Tool(self.id.to_owned(), "source");
        let color = if self.hover == Some(&hit) { MINT } else { SUB };
        self.label(
            rect(side, y, r.x - 2 * side, height),
            11,
            if slot.is_some_and(|v| v.stale) {
                SUN
            } else {
                SUB
            },
            &value,
            false,
            false,
        );
        self.label(r, 11, color, name, false, false);
        self.glyph(
            rect(r.x + r.w - d.px(13), r.y, d.px(13), height),
            10,
            color,
            "\u{e8a7}",
        );
        self.mark(r, hit);
    }
}

pub(in crate::desktop_surface::native) fn render_weather(
    spec: &Value,
    bounds: Rect,
    scale: f32,
    hover: Option<&Hit>,
    slot: Option<&Slot>,
    mode: (bool, usize),
    activity: &super::super::activity::Activity,
) -> Option<Output> {
    let (daily, page) = mode;
    let d = Dpi(scale.clamp(0.5, 8.));
    let mut b = Board {
        activity,
        p: Painter::new(bounds.w, bounds.h)?,
        id: spec["id"].as_str()?,
        bounds,
        d,
        clip: rect(0, 0, bounds.w, bounds.h),
        hover,
        drop: None,
        hits: Vec::new(),
        visible: Vec::new(),
        resolved: 0,
    };
    let bar = header_height(scale);
    let folded = bounds.h <= bar;
    b.shell(spec["opacity"].as_f64().unwrap_or(0.84), bar, 0);
    b.weather_header(spec, slot, bar, folded);
    if !folded {
        let pad = d.px(16);
        let pane = content_bounds(spec, d, bounds);
        let foot = pane.h - d.px(29);
        let body = rect(pad, bar, (pane.w - pad * 2).max(1), foot - bar);
        if let Some(s) = slot
            && let Some(report) = s.report.as_ref()
        {
            let controls = d.px(26);
            let expanded = body.h >= d.px(170);
            let top = if expanded {
                (body.h * 39 / 100).clamp(d.px(69), d.px(128))
            } else {
                body.h
            };
            b.weather_now(report, rect(body.x, body.y, body.w, top), s.stale);
            if expanded {
                let page = page.min(report.hours.len().saturating_sub(1) / 6);
                let split = body.h - top >= d.px(257);
                let parts = if split { 2 } else { 1 };
                for i in 0..parts {
                    let day = if split { i == 1 } else { daily };
                    let y = body.y + top + i * (body.h - top) / parts;
                    let end = body.y + top + (i + 1) * (body.h - top) / parts;
                    b.period_buttons(rect(body.x, y, body.w, controls), day, report, page, split);
                    let gap = d.px(3);
                    b.forecast(
                        rect(
                            body.x - d.px(6),
                            y + controls + gap,
                            body.w + d.px(12),
                            end - y - controls - gap,
                        ),
                        report,
                        day,
                        page,
                        s.stale,
                    );
                }
            }
        } else {
            let err = slot.and_then(|s| s.error);
            let label = if slot.is_some_and(|s| s.retrying()) {
                t(
                    "暂时无法连接，正在重试…",
                    "Connection interrupted. Retrying…",
                )
            } else if slot.is_some_and(|s| s.busy) || err.is_none() {
                t("正在获取天气…", "Getting the forecast…")
            } else {
                err?.text()
            };
            let mid = body.y + body.h / 2;
            b.glyph(
                rect(body.x, mid - d.px(37), body.w, d.px(32)),
                24,
                MINT,
                if err.is_some() {
                    "\u{e946}"
                } else {
                    "\u{e753}"
                },
            );
            b.label(
                rect(body.x, mid + d.px(1), body.w, d.px(24)),
                12,
                SUB,
                label,
                false,
                true,
            );
        }
        b.box_fill(rect(pad, foot, pane.w - pad * 2, 1), 0, HAIRLINE);
        b.source_and_time(slot, foot);
        if spec["temporary"] == true {
            b.visit_footer(spec, 0)
        }
        if spec["windowLocked"] != true {
            b.resize()
        }
    }
    Some(Output {
        bitmap: b.p.finish(),
        hits: b.hits,
        max_scroll: 0,
        visible: vec![],
        resolved: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::Day;
    use serde_json::json;
    fn report() -> Report {
        let time = 1798560000;
        let current = Hour {
            time,
            temp: -12,
            code: 96,
            day: false,
            rain: None,
        };
        let days = (0..7)
            .map(|i| Day {
                time: time + i * 86400,
                low: -23,
                high: -10,
                code: 73,
                rain: Some(83),
            })
            .collect();
        let hours = (1..=24)
            .map(|i| Hour {
                time: time + 3600 * i,
                ..current.clone()
            })
            .collect();
        Report {
            received: time,
            offset: 28800,
            feels: Some(-14),
            humidity: Some(98),
            wind: Some(1.2),
            current,
            hours,
            days,
        }
    }
    #[test]
    fn refresh_respects_local_midnight_and_forecast_time() {
        let mut r = report();
        assert!(r.valid());
        assert_eq!(clock(r.local(r.current.time)), "00:00");
        assert_eq!(r.refresh_at() - r.received, 1800);
        r.received -= 15;
        assert_eq!(r.refresh_at() - r.received, 15);
    }
    #[test]
    fn hit_regions_are_clipped_to_the_visible_card_at_each_dpi() {
        let spec = json!({"kind":"weather","id":"test","place":{"name":"Example – a long place name","area":"Region"},"autoFold":true});
        let mut slot = Slot::default();
        slot.report = Some(report());
        for scale in [1., 1.25, 1.5, 2.] {
            let d = Dpi(scale);
            for (w, h) in [(306, 40), (306, 181), (320, 244), (376, 310), (480, 506)] {
                for daily in [false, true] {
                    let bounds = rect(53, 79, d.px(w), d.px(h));
                    let out = render_weather(
                        &spec,
                        bounds,
                        scale,
                        None,
                        Some(&slot),
                        (daily, 2),
                        &Default::default(),
                    )
                    .unwrap();
                    assert!(out.visible.is_empty());
                    let mut controls = Vec::new();
                    for (r, k) in &out.hits {
                        assert_eq!(*r, r.clip(bounds));
                        assert!(matches!(
                            k,
                            Hit::Header(_) | Hit::Body(_) | Hit::Tool(..) | Hit::Resize(_)
                        ));
                        if let Hit::Tool(_, name) = k {
                            if h == 40 {
                                assert!(matches!(*name, "more" | "fold" | "source"))
                            }
                            assert!(
                                controls.iter().all(|other| !r.intersects(*other)),
                                "{w}x{h} at {scale}: {name}"
                            );
                            controls.push(*r);
                        }
                    }
                    assert!(
                        out.hits
                            .iter()
                            .any(|(_, k)| matches!(k, Hit::Tool(_, "source")))
                    );
                }
            }
        }
    }
}
