//! Time cards share the board frame and contain no files or drop targets.
use super::*;
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetSystemTimeAsFileTime,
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

const UNIX_EPOCH: i64 = 11_644_473_600;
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
fn minute_target(now: FILETIME, minutes: u64) -> Option<i64> {
    if minutes == 0 {
        return None;
    }
    ticks(now)
        .div_ceil(TICKS_PER_SECOND)
        .checked_add(minutes.checked_mul(60)?)?
        .try_into()
        .ok()
}

fn to_local(seconds: i64) -> Option<SYSTEMTIME> {
    let target = u64::try_from(seconds).ok()?.checked_mul(TICKS_PER_SECOND)?;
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
    Some(local)
}

// Relative timers keep the actual instant, even across a time-zone or
// daylight-saving transition. Calendar dates stay in local wall time.
pub(in crate::desktop_surface::native) fn configure_timer(
    spec: &mut Value,
    input: &str,
) -> Option<()> {
    let input = input.trim();
    let relative = input.bytes().all(|b| b.is_ascii_digit());
    let (display, duration) = if relative {
        let minutes = input.parse::<u64>().ok()?;
        let target = minute_target(utc_now(), minutes)?;
        (
            timestamp(&to_local(target)?, true),
            Some((minutes, target - UNIX_EPOCH)),
        )
    } else {
        let (target, _) = deadline(input)?;
        (timestamp(&target, input.matches(':').count() == 2), None)
    };
    let o = spec.as_object_mut()?;
    if let Some((minutes, when)) = duration {
        o.insert("durationMinutes".into(), minutes.into());
        o.insert("deadlineUtc".into(), when.into());
    } else {
        o.remove("durationMinutes");
        o.remove("deadlineUtc");
    }
    o.entry("seconds")
        .or_insert_with(|| Value::Bool(relative || display.len() > 16));
    o.insert("deadline".into(), display.into());
    Some(())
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

fn target_time(spec: &Value) -> Option<(SYSTEMTIME, i64)> {
    if let Some(at) = spec["deadlineUtc"].as_i64()
        && spec["durationMinutes"].as_u64().is_some_and(|m| m > 0)
    {
        let target = at.checked_add(UNIX_EPOCH)?;
        return Some((to_local(target)?, target));
    }
    deadline(text(spec, "deadline"))
}

fn countdown(spec: &Value) -> Option<(SYSTEMTIME, i64)> {
    let (local, target) = target_time(spec)?;
    Some((local, bounded_remaining(spec, target, seconds(utc_now()))))
}

// A minute-only display changes on boundaries relative to the timer, not
// necessarily on the system minute. Once the timer expires there is no wake.
pub(in crate::desktop_surface::native) fn timer_tick(
    spec: &Value,
) -> Option<(i64, i64, Option<std::time::Duration>)> {
    let (_, target) = target_time(spec)?;
    let stamp = utc_now();
    let now = seconds(stamp);
    let key = bounded_remaining(spec, target, now);
    let wake = (key > 0).then(|| {
        let next = if spec["seconds"] == true {
            now + 1
        } else {
            target - key + 60
        };
        let millis =
            ((next - now).clamp(1, 60) as u64) * 1000 - ticks(stamp) % TICKS_PER_SECOND / 10000;
        std::time::Duration::from_millis(millis + 8)
    });
    Some((target, key, wake))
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
        return t("时间到", "Time's up").into();
    }
    if left < 3600 {
        if show_seconds {
            return format!("{:02}:{:02}", left / 60, left % 60);
        }
        return format!("{} {}", (left + 59) / 60, t("分钟", "min"));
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
            if (popup && key != "close") || (key == "deadline" && folded) {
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
            self.glyph(rect(left, 0, d.px(18), bar), 15, MINT, "\u{e916}");
            left += d.px(23);
        }
        let title = match text(spec, "title").trim() {
            "" => t("倒计时", "Countdown"),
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

    fn timer_button(&mut self, r: Rect, key: &'static str, label: &str, active: bool) {
        let d = self.d;
        let hit = Hit::Tool(self.id.to_owned(), key);
        let hot = self.hover == Some(&hit);
        self.box_fill(r, 6, if active { SELECT } else { 0x32101722 });
        if hot {
            self.box_fill(r, 6, HOVER);
        }
        self.edge(r, 6, if hot || active { SEL_EDGE } else { HAIRLINE });
        let font = if r.h < d.px(28) { 12 } else { 13 };
        self.label(r, font, if active { MINT } else { INK }, label, true, true);
        self.mark(r, hit);
    }

    // Anchor the row to the bottom in all three states so that the controls
    // stay under the pointer. The non-interactive unit clears the resize grip.
    fn timer_presets(&mut self, area: Rect, minutes: Option<u64>) -> Rect {
        let d = self.d;
        let presets = super::super::widgets::PRESETS;
        let narrow = area.w < d.px(252);
        let compact = area.h < d.px(108);
        let h = d.px(if compact { 26 } else { 30 });
        let y = area.y + area.h - h - d.px(if compact { 9 } else { 14 });
        let unit = t("分钟", "min");
        let unit_w = self.p.measure(unit, d.px(12), false) + d.px(2);
        let grid = Grid {
            cols: presets.len() as i32,
            area: area.w - unit_w - d.px(if narrow { 4 } else { 8 }),
            gap: d.px(if narrow { 2 } else { 5 }),
            row: h,
            edge: 0,
            list: false,
        };
        for (col, (key, n)) in presets.into_iter().enumerate() {
            let r = grid.cell(area.x, y, col as i32);
            self.timer_button(r, key, &n.to_string(), minutes == Some(n.into()));
        }
        self.label(
            rect(area.x + area.w - unit_w, y, unit_w, h),
            12,
            SUB,
            unit,
            false,
            true,
        );
        rect(area.x, area.y, area.w, y - area.y)
    }

    fn timer_done(&mut self, area: Rect, value: &str, repeat: bool, popup: bool) {
        let d = self.d;
        let (key, action) = if repeat {
            ("timer-repeat", t("再来一次", "Start again"))
        } else {
            ("timer-reset", t("重新设置", "Set again"))
        };
        let inline = !popup && area.h < d.px(72);
        let gap = d.px(if inline { 12 } else { 8 });
        let button = if popup {
            0
        } else {
            self.p.measure(action, d.px(13), true) + d.px(24)
        };
        let side = if inline { button + gap } else { 0 };
        let below = if popup || inline { 0 } else { d.px(28) + gap };
        let limit = if inline { 17 } else { 24 };
        let font = self.time_size(value, area.w - side - d.px(limit + 12), limit);
        let mark = d.px(font + 7);
        let title = self.p.measure(value, d.px(font), true) + d.px(4);
        let x = area.x + (area.w - mark - title - side) / 2;
        let h = d.px(font * 4 / 3);
        let y = area.y + (area.h - h - below) / 2;
        self.glyph(rect(x, y, d.px(font), h), font - 1, MINT, "\u{e73e}");
        self.label(rect(x + mark, y, title, h), font, INK, value, true, true);
        if !popup {
            let bx = if inline {
                x + mark + title + gap
            } else {
                area.x + (area.w - button) / 2
            };
            let by = if inline {
                area.y + (area.h - d.px(28)) / 2
            } else {
                y + h + gap
            };
            self.timer_button(rect(bx, by, button, d.px(28)), key, action, false);
        }
    }

    fn time_body(&mut self, area: Rect, value: &str, detail: &str, fraction: Option<f32>) {
        let d = self.d;
        let note_h = if area.h < d.px(72) { 0 } else { d.px(18) };
        let track_h = if fraction.is_some() { d.px(10) } else { 0 };
        let available = (area.h - note_h - track_h - d.px(10)).max(1);
        let limit = (available as f32 / (1.32 * d.0)) as i32;
        let font = self.time_size(value, area.w - d.px(4), limit.min(112));
        let line = d.px(font * 4 / 3).min(available);
        let top = area.y + (area.h - line - note_h - track_h) / 2 - d.px(2);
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
            12,
            SUB,
            detail,
            false,
            true,
        );
        if let Some(fraction) = fraction {
            let w = (area.w * 2 / 3).min(d.px(184));
            let y = top + line + note_h + d.px(6);
            let mut track = rect(area.x + (area.w - w) / 2, y, w, d.px(3));
            self.box_fill(track, 2, HAIRLINE);
            track.w = (w as f32 * fraction.clamp(0., 1.)).round() as i32;
            self.box_fill(track, 2, MINT);
        }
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
    let popup = spec["temporary"] == true;
    let timer = countdown(spec);
    let value = match &timer {
        Some((_, left)) => duration(*left, spec["seconds"] == true),
        None if popup || folded => t("未设置", "Not set").into(),
        None => t("选择时长", "Choose a duration").into(),
    };
    b.shell(spec, bar, 0);
    b.time_header(spec, bar, folded, &value);
    if !folded {
        let pane = content_bounds(spec, d, bounds);
        let pad = d.px(if pane.w < d.px(280) { 10 } else { 14 });
        let area = rect(pad, bar, pane.w - 2 * pad, pane.h - bar);
        if area.w > 0 && area.h > 0 {
            b.clip(area);
            let minutes = spec["durationMinutes"]
                .as_u64()
                .filter(|&n| n > 0 && timer.is_some());
            let area = if popup {
                area
            } else {
                b.timer_presets(area, minutes)
            };
            match timer {
                None => {
                    let font = b.time_size(&value, area.w - d.px(8), 22);
                    b.label(area, font, INK, &value, true, true);
                }
                Some((_, 0)) => b.timer_done(area, &value, minutes.is_some(), popup),
                Some((target, left)) => {
                    let detail = if minutes.is_some_and(|n| n < 24 * 60) {
                        let time = digits(
                            target.wHour.into(),
                            target.wMinute.into(),
                            target.wSecond.into(),
                            spec["seconds"] == true,
                        );
                        crate::i18n::fmt!("{time} 结束","Ends at {time}";time)
                    } else {
                        timestamp(&target, text(spec, "deadline").matches(':').count() == 2)
                    };
                    let fraction = minutes.map(|n| left as f32 / (n as f32 * 60.));
                    b.time_body(area, &value, &detail, fraction);
                }
            }
            b.unclip();
        }
        if popup {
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

    fn parse_deadline(input: &str) -> Option<String> {
        let mut s = json!({});
        configure_timer(&mut s, input)?;
        Some(s["deadline"].as_str()?.to_owned())
    }
    fn after_minutes(now: FILETIME, minutes: u64) -> Option<String> {
        Some(timestamp(&to_local(minute_target(now, minutes)?)?, true))
    }
    fn tick_key(spec: &Value) -> i64 {
        timer_tick(spec).map_or(-1, |x| x.1)
    }

    #[test]
    fn presets_are_anchored_once_and_replaced_by_calendar_times() {
        let mut spec = json!({"kind":"countdown","seconds":false});
        configure_timer(&mut spec, "5").unwrap();
        let target = spec["deadlineUtc"].as_i64().unwrap();
        assert_eq!(timer_tick(&spec).unwrap().0, target + UNIX_EPOCH);
        assert_eq!(spec["seconds"], false);
        let retained = spec.clone();
        assert!(configure_timer(&mut spec, "0").is_none());
        assert_eq!(spec, retained);
        configure_timer(&mut spec, "2001-02-03 01:02:03").unwrap();
        assert!(spec.get("durationMinutes").is_none() && spec.get("deadlineUtc").is_none());
        assert_eq!(timer_tick(&spec).unwrap().2, None);
    }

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
        assert_eq!(duration(60, false), format!("1 {}", t("分钟", "min")));
        assert_ne!(duration(60, false), duration(1, true));
        assert_eq!(duration(1, true), "00:01");
        assert_eq!(duration(45 * 60, true), "45:00");
        assert_eq!(duration(3600, true), "01:00:00");
        assert_eq!(duration(0, true), t("时间到", "Time's up"));
        assert!(duration(2 * 86_400 + 3661, true).ends_with("01:01:01"));
        assert_eq!(
            tick_key(&json!({"kind":"countdown","deadline":"2000-02-29"})),
            0
        );
    }

    #[test]
    fn countdown_controls_fit_the_visible_board_and_stay_put_between_states() {
        let presets = super::super::super::widgets::PRESETS;
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let d = Dpi(scale);
            for (w, h) in [(224, 40), (224, 124), (300, 172), (322, 188), (438, 278)] {
                let bounds = rect(-300, 81, d.px(w), d.px(h));
                let mut initial = None;
                for (deadline, minutes, done) in [
                    ("", 0, false),
                    ("2099-12-31 11:30:00", 0, false),
                    ("2099-12-31 11:30:00", 5, false),
                    ("2000-02-29", 0, true),
                    ("2000-02-29", 5, true),
                ] {
                    let spec = json!({"id":"t","kind":"countdown","title":"Holiday 新年倒计时 Calendar",
                        "deadline":deadline,"durationMinutes":minutes,"seconds":true,"autoFold":true});
                    let hover = Hit::Tool("t".into(), "timer-5");
                    let out = render_time(&spec, bounds, scale, Some(&hover), &Default::default())
                        .unwrap();
                    assert!(out.visible.is_empty());
                    let mut buttons = Vec::new();
                    let mut names = Vec::new();
                    let mut row = Vec::new();
                    for (r, hit) in &out.hits {
                        assert_eq!(*r, r.clip(bounds));
                        match hit {
                            Hit::Tool(_, name) => {
                                if presets.iter().any(|(key, _)| key == name) {
                                    assert!(r.w >= d.px(21) && r.h >= d.px(25));
                                    row.push((*r, *name));
                                }
                                names.push(*name);
                            }
                            Hit::Resize(_) => names.push("resize"),
                            Hit::Body(_) | Hit::Header(_) => continue,
                            _ => panic!("unexpected hit target"),
                        }
                        assert!(buttons.iter().all(|other| !r.intersects(*other)));
                        buttons.push(*r);
                    }
                    assert!(names.contains(&"more") && names.contains(&"fold"));
                    if h == 40 {
                        assert_eq!(names.len(), 2);
                        continue;
                    }
                    assert!(names.contains(&"resize"));
                    assert_eq!(names.contains(&"timer-repeat"), done && minutes > 0);
                    assert_eq!(names.contains(&"timer-reset"), done && minutes == 0);
                    assert!(names.contains(&"deadline"));
                    assert!(row.iter().map(|p| p.1).eq(presets.map(|p| p.0)));
                    assert!(
                        row.windows(2)
                            .all(|p| p[0].0.y == p[1].0.y && p[0].0.x < p[1].0.x)
                    );
                    let expected = initial.get_or_insert_with(|| row.clone());
                    assert_eq!(row, *expected);
                }
            }
        }
    }

    #[test]
    fn presets_distinguish_hover_from_the_selected_duration() {
        let draw = |minutes, hover: Option<&Hit>| {
            let spec = json!({"id":"t","kind":"countdown","deadline":"2099-12-31 11:30:00",
                "durationMinutes":minutes,"seconds":true});
            render_time(&spec, rect(0, 0, 322, 188), 1., hover, &Default::default()).unwrap()
        };
        let hot = Hit::Tool("t".into(), "timer-5");
        let normal = draw(3, None);
        let hover = draw(3, Some(&hot));
        let active = draw(5, None);
        let r = normal.hits.iter().find(|(_, h)| h == &hot).unwrap().0;
        // Sample the button surface away from its rounded corners and label.
        let pixel = ((r.y + 4) * 322 + r.x + r.w / 2) as usize;
        assert_ne!(normal.bitmap.pixels()[pixel], hover.bitmap.pixels()[pixel]);
        assert_ne!(normal.bitmap.pixels()[pixel], active.bitmap.pixels()[pixel]);
        assert_ne!(hover.bitmap.pixels()[pixel], active.bitmap.pixels()[pixel]);
    }

    #[test]
    fn temporary_countdown_does_not_offer_persistent_edits() {
        for deadline in ["", "2000-02-29", "2099-12-31 11:30:00"] {
            let spec = json!({"id":"t","kind":"countdown","temporary":true,"widgetCount":2,
                "deadline":deadline,"durationMinutes":5,"seconds":true});
            let out =
                render_time(&spec, rect(34, 56, 372, 210), 1., None, &Default::default()).unwrap();
            assert!(
                out.hits
                    .iter()
                    .any(|(_, h)| matches!(h, Hit::Tool(_, "close")))
            );
            assert!(out.hits.iter().all(|(_, h)| matches!(
                h,
                Hit::Header(_)
                    | Hit::Body(_)
                    | Hit::Tool(_, "back-widget" | "next-widget" | "close")
            )));
        }
    }
}
