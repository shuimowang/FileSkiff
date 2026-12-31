//! Time cards share the board frame and contain no files or drop targets.
use super::*;
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::{GetLocalTime, GetSystemTimeAsFileTime},
        Time::{
            FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx,
            TzSpecificLocalTimeToSystemTimeEx,
        },
    },
};

fn date(d: &SYSTEMTIME) -> String {
    format!("{:04}-{:02}-{:02}", d.wYear, d.wMonth, d.wDay)
}

fn timestamp(d: &SYSTEMTIME, precise: bool) -> String {
    let time = digits(d.wHour.into(), d.wMinute.into(), d.wSecond.into(), precise);
    format!("{} {time}", date(d))
}

fn weekday(day: u16) -> &'static str {
    match day {
        0 => t("周日", "Sun"),
        1 => t("周一", "Mon"),
        2 => t("周二", "Tue"),
        3 => t("周三", "Wed"),
        4 => t("周四", "Thu"),
        5 => t("周五", "Fri"),
        _ => t("周六", "Sat"),
    }
}

const TICKS_PER_SECOND: u64 = 10_000_000;

fn ticks(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn seconds(ft: FILETIME) -> i64 {
    (ticks(ft) / TICKS_PER_SECOND) as i64
}

fn utc_now() -> FILETIME {
    let mut now = FILETIME::default();
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    now
}

fn number(s: &str, width: usize) -> Option<u16> {
    if s.len() > width || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

// Save a local wall time, but compute the interval in UTC. Round-trip the
// target to reject skipped local times at the spring daylight-saving change.
fn deadline(input: &str) -> Option<(SYSTEMTIME, i64)> {
    let mut parts = input.split_whitespace();
    let (year, rest) = parts.next()?.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    let (hour, rest) = parts.next().unwrap_or("00:00").split_once(':')?;
    let (minute, second) = rest.split_once(':').unwrap_or((rest, "0"));
    if parts.next().is_some() || year.len() != 4 {
        return None;
    }
    let local = SYSTEMTIME {
        wYear: number(year, 4)?,
        wMonth: number(month, 2)?,
        wDay: number(day, 2)?,
        wHour: number(hour, 2)?,
        wMinute: number(minute, 2)?,
        wSecond: number(second, 2)?,
        ..Default::default()
    };
    let mut utc = SYSTEMTIME::default();
    let mut check = SYSTEMTIME::default();
    let mut ft = FILETIME::default();
    unsafe {
        if SystemTimeToFileTime(&local, &mut ft) == 0
            || TzSpecificLocalTimeToSystemTimeEx(std::ptr::null(), &local, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut check) == 0
            || SystemTimeToFileTime(&utc, &mut ft) == 0
        {
            return None;
        }
    }
    (check.wYear == local.wYear
        && check.wMonth == local.wMonth
        && check.wDay == local.wDay
        && check.wHour == local.wHour
        && check.wMinute == local.wMinute
        && check.wSecond == local.wSecond)
        .then_some((local, seconds(ft)))
}

// Resolve relative minutes exactly once on input. Rounding the start up to
// the next second prevents a timer set at 12:00:59.8 from finishing early.
fn after_minutes(now: FILETIME, minutes: u64) -> Option<String> {
    if minutes == 0 {
        return None;
    }
    let target = ticks(now)
        .div_ceil(TICKS_PER_SECOND)
        .checked_add(minutes.checked_mul(60)?)?
        .checked_mul(TICKS_PER_SECOND)?;
    let ft = FILETIME {
        dwLowDateTime: target as u32,
        dwHighDateTime: (target >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
            || local.wYear > 9999
        {
            return None;
        }
    }
    Some(timestamp(&local, true))
}

pub(in crate::desktop_surface::native) fn parse_deadline(input: &str) -> Option<String> {
    let input = input.trim();
    if input.bytes().all(|c| c.is_ascii_digit()) {
        return after_minutes(utc_now(), input.parse().ok()?);
    }
    deadline(input).map(|(target, _)| timestamp(&target, input.matches(':').count() == 2))
}

fn local_time() -> SYSTEMTIME {
    let mut local = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut local) };
    local
}

fn remaining(target: i64, now: i64, show_seconds: bool) -> i64 {
    let left = (target - now).max(0);
    if show_seconds {
        left
    } else {
        (left + 59) / 60 * 60
    }
}

// The target is rounded up to avoid ringing early. Keep the first reading
// within the requested duration, without changing that target.
fn bounded_remaining(spec: &Value, target: i64, now: i64) -> i64 {
    let left = remaining(target, now, spec["seconds"] == true);
    match spec["durationMinutes"].as_i64() {
        Some(minutes) if minutes > 0 => left.min(minutes.saturating_mul(60)),
        _ => left,
    }
}

fn countdown(spec: &Value) -> Option<(SYSTEMTIME, i64)> {
    let (local, target) = deadline(text(spec, "deadline"))?;
    Some((local, bounded_remaining(spec, target, seconds(utc_now()))))
}

// Key the cached bitmap to the time users can actually see, including
// changes to the local date/time zone. Finished countdowns stay at zero.
pub(in crate::desktop_surface::native) fn tick_key(spec: &Value) -> i64 {
    if spec["kind"] == "countdown" {
        return countdown(spec).map_or(-1, |(_, left)| left);
    }
    let mut ft = FILETIME::default();
    unsafe { SystemTimeToFileTime(&local_time(), &mut ft) };
    let unit = if spec["seconds"] == true { 1 } else { 60 };
    seconds(ft) / unit
}

fn digits(hour: i64, minute: i64, second: i64, show_seconds: bool) -> String {
    if show_seconds {
        format!("{hour:02}:{minute:02}:{second:02}")
    } else {
        format!("{hour:02}:{minute:02}")
    }
}

fn duration(left: i64, show_seconds: bool) -> String {
    if left == 0 {
        return t("已到期", "Time's up").into();
    }
    let clock = digits(left / 3600 % 24, left / 60 % 60, left % 60, show_seconds);
    let days = left / 86_400;
    if days > 0 {
        let label = crate::i18n::fmt!("{days} 天","{days}d";days);
        format!("{label}  {clock}")
    } else {
        clock
    }
}

fn reading(spec: &Value) -> (String, String) {
    let show_seconds = spec["seconds"] == true;
    if spec["kind"] == "countdown" {
        return match countdown(spec) {
            Some((target, left)) => (
                duration(left, show_seconds),
                timestamp(&target, text(spec, "deadline").matches(':').count() == 2),
            ),
            None => (t("未设置", "Not set").into(), String::new()),
        };
    }
    let now = local_time();
    (
        digits(
            now.wHour.into(),
            now.wMinute.into(),
            now.wSecond.into(),
            show_seconds,
        ),
        format!("{}    {}", date(&now), weekday(now.wDayOfWeek)),
    )
}

impl Board<'_> {
    // Scale the digits to the actual glyph widths, including translated day
    // units. Leave a small margin for integer font hinting at fractional DPI.
    fn time_size(&self, value: &str, width: i32, limit: i32) -> i32 {
        let mut size = limit.min((384. / self.d.0) as i32).max(11);
        while size > 11 {
            let measured = self.p.measure(value, self.d.px(size), true);
            if measured <= width {
                break;
            }
            size = (size * width.max(1) / measured.max(1)).clamp(11, size - 1);
        }
        size
    }

    fn time_header(&mut self, spec: &Value, bar: i32, folded: bool, value: &str) {
        let d = self.d;
        let popup = spec["temporary"] == true;
        let timer = spec["kind"] == "countdown";
        let auto = spec["autoFold"] == true;
        let dim = d.px(29);
        let mut right = self.bounds.w - d.px(6);
        for (key, icon, active) in [
            if popup {
                ("close", "\u{e711}", false)
            } else {
                ("more", "\u{e712}", false)
            },
            ("fold", if auto { "\u{e718}" } else { "\u{e70e}" }, auto),
            ("deadline", "\u{e70f}", false),
        ] {
            if (popup && key != "close") || (key == "deadline" && (!timer || folded)) {
                continue;
            }
            right -= dim;
            self.tool(
                rect(right, (bar - dim) / 2, dim, dim),
                key,
                icon,
                14,
                active,
            );
            right -= d.px(2);
        }
        let mut left = d.px(12);
        if folded {
            let font = self.time_size(value, right - left - d.px(44), 16);
            let w = self.p.measure(value, d.px(font), true) + d.px(4);
            right -= w;
            self.label(rect(right, 0, w, bar), font, MINT, value, true, true);
            right -= d.px(7);
        }
        if !folded || right - left >= d.px(86) {
            let icon = if timer { "\u{e787}" } else { "\u{e823}" };
            self.glyph(rect(left, 0, d.px(18), bar), 15, MINT, icon);
            left += d.px(23);
        }
        let title = match text(spec, "title").trim() {
            "" if timer => t("倒计时", "Countdown"),
            "" => t("时钟", "Clock"),
            other => other,
        };
        self.label(
            rect(left, 0, right - left, bar),
            14,
            INK,
            title,
            true,
            false,
        );
    }

    fn time_body(&mut self, area: Rect, value: &str, detail: &str) {
        let d = self.d;
        let note_size = if area.h < d.px(104) { 12 } else { 14 };
        let note_h = if detail.is_empty() || area.h < d.px(60) {
            0
        } else {
            d.px(note_size + 9)
        };
        let available = (area.h - note_h - d.px(14)).max(1);
        let limit = (available as f32 / (1.32 * d.0)) as i32;
        let font = self.time_size(value, area.w - d.px(4), limit.min(112));
        let line = d.px(font * 4 / 3).min(available);
        let top = area.y + (area.h - line - note_h) / 2 - d.px(3);
        self.label(
            rect(area.x, top, area.w, line),
            font,
            INK,
            value,
            true,
            true,
        );
        self.label(
            rect(area.x, top + line, area.w, note_h),
            note_size,
            SUB,
            detail,
            false,
            true,
        );
    }
}

pub(in crate::desktop_surface::native) fn render_time(
    spec: &Value,
    bounds: Rect,
    scale: f32,
    hover: Option<&Hit>,
    activity: &super::super::activity::Activity,
) -> Option<Output> {
    if !scale.is_finite() || scale <= 0. || bounds.w <= 0 || bounds.h <= 0 {
        return None;
    }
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
    let (value, detail) = reading(spec);
    b.shell(spec, bar, 0);
    b.time_header(spec, bar, folded, &value);
    if !folded {
        let pane = content_bounds(spec, d, bounds);
        let pad = d.px(14);
        let area = rect(pad, bar, pane.w - 2 * pad, pane.h - bar);
        if area.w > 0 && area.h > 0 {
            b.clip(area);
            b.time_body(area, &value, &detail);
            b.unclip();
        }
        if spec["temporary"] == true {
            b.visit_footer(spec, 0);
        } else if spec["windowLocked"] != true {
            b.resize();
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
    use serde_json::json;

    #[test]
    fn validates_local_dates_without_rolling_invalid_entries_forward() {
        for (input, expected) in [
            ("2028-2-29", "2028-02-29 00:00"),
            (" 2000-02-29  8:30 ", "2000-02-29 08:30"),
            ("2028-12-31 23:59:59", "2028-12-31 23:59:59"),
        ] {
            assert_eq!(parse_deadline(input).as_deref(), Some(expected));
        }
        for input in [
            "",
            "0",
            "-2",
            "1.5",
            "18446744073709551615",
            "2026-2-29",
            "2100-02-29",
            "2028-04-31",
            "2028-00-21",
            "2028-13-01",
            "2028-01-00",
            "2028-01-01 24:00",
            "2028-01-01 00:60",
            "2028-01-01 00:00:60",
            "2028-01-01 12:30 junk",
            "2028-01-01 12:",
            "2028-01-01 +1:02",
            "2028年01月01日",
        ] {
            assert!(parse_deadline(input).is_none(), "{input}");
        }
    }

    #[test]
    fn relative_minutes_are_resolved_only_once_and_never_rounded_down() {
        let (_, start) = deadline("2027-12-31 23:39:59").unwrap();
        let ft = |fraction: u64| {
            let t = start as u64 * TICKS_PER_SECOND + fraction;
            FILETIME {
                dwLowDateTime: t as u32,
                dwHighDateTime: (t >> 32) as u32,
            }
        };
        assert_eq!(
            after_minutes(ft(0), 25).as_deref(),
            Some("2028-01-01 00:04:59")
        );
        let target = after_minutes(ft(TICKS_PER_SECOND - 1), 25).unwrap();
        assert_eq!(target, "2028-01-01 00:05:00");
        assert_eq!(parse_deadline(&target), Some(target));
        assert_eq!(parse_deadline("25").unwrap().len(), 19);
        // A raw number left in storage must never restart a timer at each tick.
        assert_eq!(tick_key(&json!({"kind":"countdown","deadline":"25"})), -1);
    }

    #[test]
    fn relative_timer_starts_at_requested_minutes_and_finishes_at_target() {
        let mut spec = json!({"durationMinutes":25_u64,"seconds":true});
        assert_eq!(bounded_remaining(&spec, 1501, 0), 1500);
        assert_eq!(bounded_remaining(&spec, 1501, 2), 1499);
        assert_eq!(bounded_remaining(&spec, 1501, 1500), 1);
        assert_eq!(bounded_remaining(&spec, 1501, 1501), 0);
        spec["seconds"] = false.into();
        assert_eq!(bounded_remaining(&spec, 1501, 0), 1500);
        assert_eq!(bounded_remaining(&json!({"seconds":true}), 1501, 0), 1501);
    }

    #[test]
    fn minute_and_second_readings_finish_only_at_the_deadline() {
        assert_eq!(digits(0, 7, 9, true), "00:07:09");
        assert_eq!(digits(23, 59, 59, false), "23:59");
        assert_eq!(remaining(120, 59, false), 120);
        assert_eq!(remaining(120, 60, false), 60);
        assert_eq!(remaining(120, 119, false), 60);
        assert_eq!(remaining(120, 119, true), 1);
        assert_eq!(remaining(120, 120, true), 0);
        assert_eq!(remaining(120, 121, false), 0);
        assert_eq!(duration(60, false), "00:01");
        assert_eq!(duration(1, true), "00:00:01");
        assert!(duration(2 * 86_400 + 3661, true).ends_with("01:01:01"));
        assert_eq!(
            tick_key(&json!({"kind":"countdown","deadline":"2000-02-29"})),
            0
        );
    }

    #[test]
    fn clock_and_countdown_controls_fit_the_visible_board() {
        for scale in [1., 1.25, 1.5, 2.] {
            let d = Dpi(scale);
            for kind in ["clock", "countdown"] {
                let spec = json!({"id":"t","kind":kind,"title":"Holiday 新年倒计时 Calendar",
                    "deadline":"2099-12-31 11:30:00","seconds":true,"autoFold":true});
                let hover = Hit::Tool("t".into(), "deadline");
                for (w, h) in [(224, 40), (224, 124), (300, 172), (438, 278)] {
                    let bounds = rect(-300, 81, d.px(w), d.px(h));
                    let out = render_time(&spec, bounds, scale, Some(&hover), &Default::default())
                        .unwrap();
                    assert!(out.visible.is_empty());
                    let mut buttons = Vec::new();
                    let mut names = Vec::new();
                    let mut resize = false;
                    for (r, hit) in &out.hits {
                        assert_eq!(*r, r.clip(bounds));
                        match hit {
                            Hit::Tool(_, name) => {
                                assert!(buttons.iter().all(|other| !r.intersects(*other)));
                                buttons.push(*r);
                                names.push(*name);
                            }
                            Hit::Resize(_) => resize = true,
                            Hit::Body(_) | Hit::Header(_) => (),
                            _ => panic!("unexpected hit target"),
                        }
                    }
                    assert!(names.contains(&"more") && names.contains(&"fold"));
                    assert_eq!(names.contains(&"deadline"), h > 40 && kind == "countdown");
                    assert_eq!(resize, h > 40);
                }
            }
        }
    }

    #[test]
    fn temporary_countdown_does_not_offer_persistent_edits() {
        let spec = json!({"id":"t","kind":"countdown","temporary":true,"widgetCount":2});
        let out =
            render_time(&spec, rect(34, 56, 372, 210), 1., None, &Default::default()).unwrap();
        assert!(
            out.hits
                .iter()
                .any(|(_, h)| matches!(h, Hit::Tool(_, "close")))
        );
        assert!(out.hits.iter().all(|(_, h)| matches!(
            h,
            Hit::Header(_) | Hit::Body(_) | Hit::Tool(_, "back-widget" | "next-widget" | "close")
        )));
    }
}
