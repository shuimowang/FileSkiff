//! Transient file progress. This view only samples counters the worker already
//! owns. It never enumerates paths or interprets Shell work units as bytes.
use super::{
    appearance::{BODY, LINE, META, Palette},
    view::{bytes, item_count},
    *,
};
use std::time::Instant;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
};

pub(super) const SHOW_AFTER: Duration = Duration::from_millis(280);
const SAMPLE: Duration = Duration::from_millis(200);
const HISTORY: usize = 160;

#[derive(Clone, Copy, Default)]
struct Rate {
    items: f64,
    data: f64,
}

pub(super) struct Meter {
    start: Instant,
    last: Instant,
    baseline: (u64, u64),
    paused: bool,
    smooth: Rate,
    samples: Vec<(u64, u64, Rate)>,
    stable: u8,
    reduced: bool,
}

impl Default for Meter {
    fn default() -> Self {
        let mut animate = 1i32;
        // SPI_GETCLIENTAREAANIMATION writes a single BOOL. Read it once per
        // job, not on every frame. Keep the normal setting if unavailable.
        unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                std::ptr::addr_of_mut!(animate).cast(),
                0,
            );
        }
        Self::new(Instant::now(), animate == 0)
    }
}

impl Meter {
    fn new(now: Instant, reduced: bool) -> Self {
        Self {
            start: now,
            last: now,
            baseline: (0, 0),
            paused: false,
            smooth: Rate::default(),
            samples: Vec::new(),
            stable: 0,
            reduced,
        }
    }
    pub(super) fn data_rate(&self) -> f64 {
        self.smooth.data
    }
    pub(super) fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    pub(super) fn record(&mut self, done: u64, data: u64, paused: bool) {
        self.sample(Instant::now(), done, data, paused);
    }
    fn sample(&mut self, now: Instant, done: u64, data: u64, paused: bool) {
        let reset = done < self.baseline.0 || data < self.baseline.1;
        if paused || self.paused || reset {
            self.last = now;
            self.baseline = (done, data);
            self.smooth = Rate::default();
            self.paused = paused;
            if reset {
                self.samples.clear();
            }
            self.stable = 0;
            return;
        }
        let elapsed = now.saturating_duration_since(self.last);
        if elapsed < SAMPLE {
            return;
        }
        let rate = Rate {
            items: (done - self.baseline.0) as f64 / elapsed.as_secs_f64(),
            data: (data - self.baseline.1) as f64 / elapsed.as_secs_f64(),
        };
        self.last = now;
        self.baseline = (done, data);
        let blend = |prev: f64, next: f64| {
            if prev <= 0. || next <= 0. {
                next
            } else {
                prev * 0.58 + next * 0.42
            }
        };
        self.smooth = Rate {
            items: blend(self.smooth.items, rate.items),
            data: blend(self.smooth.data, rate.data),
        };
        self.stable = if rate.items == 0. && rate.data == 0. {
            0
        } else {
            self.stable.saturating_add(1)
        };
        if self.samples.len() >= HISTORY {
            // The horizontal axis is completed work. Keep a bounded history
            // of the entire operation instead of dropping the first seconds.
            for n in 0..HISTORY / 2 {
                let (_, _, a) = self.samples[2 * n];
                let (pos, bytes, b) = self.samples[2 * n + 1];
                self.samples[n] = (
                    pos,
                    bytes,
                    Rate {
                        items: (a.items + b.items) / 2.,
                        data: (a.data + b.data) / 2.,
                    },
                );
            }
            self.samples.truncate(HISTORY / 2);
        }
        if rate.items > 0. || rate.data > 0. {
            self.samples.push((done, data, rate));
        }
    }
}

#[derive(Default)]
pub(super) struct Display {
    pub title: String,
    pub item: String,
    pub done: u64,
    pub total: u64,
    pub bytes: u64,
    pub total_bytes: Option<u64>,
    pub partial: bool,
    pub partial_done: bool,
    pub checking: Option<u64>,
    pub estimated: bool,
    pub fraction: Option<f32>,
    pub finishing: bool,
    pub paused: bool,
    pub by_bytes: bool,
    pub amount_label: Option<&'static str>,
    pub destination: String,
    pub skipped: u64,
    pub failed: u64,
}

pub(super) fn percentage(fraction: Option<f32>) -> Option<String> {
    fraction.filter(|r| r.is_finite()).map(|r| {
        // Only the final operation result can confirm a committed transfer.
        format!("{}%", (100. * r.clamp(0., 1.)).floor().min(99.) as u32)
    })
}

fn duration(seconds: f64) -> Option<String> {
    if !(0.0..=86400.).contains(&seconds) {
        return None;
    }
    let secs = seconds.ceil() as u64;
    if secs == 0 {
        return None;
    }
    let time = if secs < 3600 {
        format!("{}:{:02}", secs / 60, secs % 60)
    } else {
        format!("{}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
    };
    Some(crate::i18n::fmt!("约剩 {time}","About {time} left";time))
}

pub(super) fn label_width() -> Rems {
    rems(match crate::i18n::tag() {
        "zh-CN" | "zh-TW" => 3.2,
        "ja" => 4.5,
        "ko" => 7.0,
        _ => 5.7,
    })
}

fn short_path(path: &str) -> String {
    if path.chars().count() <= 35 {
        return path.to_owned();
    }
    let suffix: String = path
        .chars()
        .rev()
        .take(28)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let tail = suffix
        .split_once(['\\', '/'])
        .filter(|(_, s)| !s.is_empty())
        .map_or(suffix.as_str(), |(_, s)| s);
    let prefix = path.get(..3).filter(|s| s.ends_with(":\\")).unwrap_or("");
    format!("{prefix}…\\{tail}")
}

impl Display {
    fn rate(&self, r: Rate) -> f64 {
        if self.by_bytes { r.data } else { r.items }
    }
    fn eta(&self, meter: &Meter) -> Option<String> {
        if self.paused || self.finishing || meter.stable < 3 || self.fraction.is_none() {
            return None;
        }
        let rate = self.rate(meter.smooth);
        if rate <= 0. {
            return None;
        }
        let left = if self.by_bytes {
            if self.partial {
                return None;
            }
            self.total_bytes?.saturating_sub(self.bytes)
        } else {
            self.total
                .checked_sub(self.done)?
                .saturating_sub(self.failed)
        };
        duration(left as f64 / rate)
    }
    fn amount(&self) -> Option<String> {
        if self.checking.is_some() && self.total_bytes.unwrap_or_default() > 0 && self.partial {
            let size = bytes(self.total_bytes.unwrap_or_default());
            return Some(crate::i18n::fmt!("已知 {size}","{size} known";size));
        }
        let prefix = if self.estimated { "≈ " } else { "" };
        if self.partial {
            // Only the known portion is accounted for. Don't turn an
            // unmeasured folder into an empty one or claim space was freed.
            let known = self.total_bytes.unwrap_or(self.bytes);
            if known == 0 && self.bytes == 0 {
                return Some(t("大小未知", "Size unknown").to_owned());
            }
            let size = bytes(known.max(self.bytes));
            let known_text = crate::i18n::fmt!("已知 {size}","{size} known";size);
            let done = if self.partial_done && self.bytes == 0 {
                t("大小未知", "Size unknown").to_string()
            } else if self.partial_done {
                format!("≥ {}", bytes(self.bytes))
            } else {
                format!("{prefix}{}", bytes(self.bytes))
            };
            return Some(format!("{done} / {known_text}"));
        }
        if let Some(total) = self.total_bytes {
            return Some(format!(
                "{prefix}{} / {}",
                bytes(self.bytes),
                bytes(total.max(self.bytes))
            ));
        }
        (self.bytes > 0).then(|| format!("{prefix}{}", bytes(self.bytes)))
    }
    fn speed(&self, meter: &Meter) -> Option<String> {
        let rate = self.rate(meter.smooth);
        if self.paused || self.finishing || rate <= 0. {
            return None;
        }
        Some(if self.by_bytes {
            format!("{}/s", bytes(rate.round() as u64))
        } else {
            let rate = if rate >= 10. {
                format!("{rate:.0}")
            } else {
                format!("{rate:.1}")
            };
            crate::i18n::fmt!("{rate} 项/秒","{rate} items/s";rate)
        })
    }

    fn graph(&self, meter: &Meter, p: Palette) -> impl IntoElement {
        let color = if self.paused { p.warning } else { p.active };
        let total = if self.by_bytes {
            self.total_bytes.unwrap_or(0)
        } else {
            self.total
        };
        let points: Vec<_> = meter
            .samples
            .iter()
            .filter_map(|&(done, data, r)| {
                let pos = if self.by_bytes { data } else { done };
                (total > 0 && pos > 0).then(|| {
                    (
                        (pos as f64 / total as f64).min(1.) as f32,
                        self.rate(r) as f32,
                    )
                })
            })
            .collect();
        let peak = points.iter().map(|(_, y)| *y).fold(1f32, f32::max);
        let percent = self
            .fraction
            .filter(|v| v.is_finite())
            .map(|r| r.clamp(0., 0.99));
        let phase =
            (!meter.reduced && !self.paused).then(|| (meter.elapsed().as_secs_f32() / 1.7).fract());
        canvas(
            |_, _, _| (),
            move |b, _, window, _| {
                let width = f32::from(b.size.width);
                let height = f32::from(b.size.height);
                if width < 5. || height < 8. {
                    return;
                }
                let xy = |x, y| point(b.left() + px(x), b.top() + px(y));
                let h = height - 4.;
                // Resolve the graph to its actual canvas bounds so fractional
                // display scaling never shifts the bars relative to the grid.
                let mut rect = |x: f32, y: f32, w: f32, dy: f32, ink: Hsla| {
                    if w > 0. && dy > 0. {
                        window.paint_quad(fill(Bounds::new(xy(x, y), size(px(w), px(dy))), ink));
                    }
                };
                rect(0., 0., width, h, p.soft.opacity(0.55));
                for n in 1..12 {
                    rect(
                        (n as f32 * width / 12.).round(),
                        0.,
                        1.,
                        h,
                        color.opacity(0.10),
                    );
                }
                for n in 1..4 {
                    rect(
                        0.,
                        (n as f32 * h / 4.).round(),
                        width,
                        1.,
                        color.opacity(0.12),
                    );
                }
                rect(0., h, width, 4., p.divider);
                if let Some(f) = percent {
                    rect(0., h, width * f, 4., color);
                }
                if let Some(tick) = phase {
                    // This travelling highlight means activity only. Its width is
                    // independent of the confirmed progress and it never advances it.
                    let (y, dy, opacity) = if percent.is_some() {
                        (0., h, 0.07)
                    } else {
                        (h, 4., 0.88)
                    };
                    let left = width * (1.22 * tick - 0.22);
                    let right = (left + 0.22 * width).min(width);
                    rect(
                        left.max(0.),
                        y,
                        right - left.max(0.),
                        dy,
                        color.opacity(opacity),
                    );
                }
                let Some(end) = percent.filter(|f| *f > 0.) else {
                    return;
                };
                let Some((_, first)) = points.first() else {
                    return;
                };
                let y = |v: f32| h - 1. - (v / peak) * (h - 8.);
                let mut area = PathBuilder::fill();
                let mut line = PathBuilder::stroke(px(1.6));
                area.move_to(xy(0., h));
                area.line_to(xy(0., y(*first)));
                line.move_to(xy(0., y(*first)));
                let mut last = *first;
                for (pos, rate) in &points {
                    let vertex = xy(width * pos.min(end), y(*rate));
                    area.line_to(vertex);
                    line.line_to(vertex);
                    last = *rate;
                    if *pos >= end {
                        break;
                    }
                }
                let edge = width * end;
                area.line_to(xy(edge, y(last)));
                line.line_to(xy(edge, y(last)));
                area.line_to(xy(edge, h));
                area.close();
                if let Ok(shape) = area.build() {
                    window.paint_path(shape, color.opacity(0.26));
                }
                if let Ok(shape) = line.build() {
                    window.paint_path(shape, color);
                }
            },
        )
        .h(rems(3.5))
        .w_full()
        .flex_none()
    }

    pub(super) fn render(&self, meter: &Meter, p: Palette) -> Div {
        let mut title = div()
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .text_size(px(18.))
            .line_height(px(26.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(self.title.clone()),
            );
        if let Some(value) = percentage(self.fraction) {
            title = title.child(
                div()
                    .flex_none()
                    .text_color(if self.paused { p.warning } else { p.active })
                    .child(value),
            );
        }
        let mut body = div()
            .flex()
            .flex_col()
            .gap_2()
            .w_full()
            .text_color(p.ink)
            .text_size(px(BODY))
            .line_height(px(LINE))
            .child(title)
            .child(self.graph(meter, p));
        let mut row = div()
            .flex()
            .items_center()
            .gap_3()
            .text_size(px(META))
            .text_color(p.dim);
        let mut counts = vec![];
        if let Some(n) = self.checking {
            let total = self.total;
            counts.push(
                crate::i18n::fmt!("已核对 {n} / {total} 项","Checked {n} / {total} items";n,total),
            );
        } else if self.total == 1 && self.failed == 0 {
            counts.push(item_count(1));
        } else if self.total > 0 {
            let total = self.total;
            let n = self.done;
            counts.push(crate::i18n::fmt!("{n} / {total} 项","{n} / {total} items";n,total));
        } else if self.done > 0 {
            counts.push(item_count(self.done as usize))
        }
        if self.skipped > 0 {
            let n = self.skipped;
            counts.push(crate::i18n::fmt!("跳过 {n} 项","{n} skipped";n));
        }
        if self.failed > 0 {
            let n = self.failed;
            counts.push(crate::i18n::fmt!("{n} 项失败","{n} failed";n));
        }
        row = row.child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .child(counts.join("  ·  ")),
        );
        if let Some(speed) = self.speed(meter) {
            row = row.child(div().flex_none().child(speed));
        }
        body = body.child(row);
        let field_label = |label: &'static str| {
            div()
                .w(label_width())
                .flex_none()
                .text_color(p.dim)
                .child(label)
        };
        let mut amount = div().flex().items_center().gap_2();
        let label = self
            .amount_label
            .unwrap_or_else(|| t("已处理", "Processed"));
        if let Some(text) = self.amount() {
            amount = amount.child(field_label(label)).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(text),
            );
        } else {
            amount = amount.child(div().flex_1());
        }
        let eta = self.eta(meter);
        if self.total_bytes.is_some() || self.bytes > 0 || self.partial || eta.is_some() {
            if let Some(text) = eta {
                amount = amount.child(div().text_color(p.dim).flex_none().child(text));
            }
            body = body.child(amount)
        }
        for (key, label, path) in [
            ("progress-name", t("名称", "Name"), &self.item),
            ("progress-target", t("目标", "To"), &self.destination),
        ] {
            if path.is_empty() {
                continue;
            }
            let hint = path.to_owned();
            let name = if key == "progress-name" {
                Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(path)
                    .to_owned()
            } else {
                short_path(path)
            };
            body = body.child(
                div()
                    .id(key)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(field_label(label))
                    .child(div().min_w_0().flex_1().truncate().child(name))
                    .tooltip(move |w, cx| {
                        gpui_component::tooltip::Tooltip::new(hint.clone()).build(w, cx)
                    }),
            );
        }
        body
    }
}

/// Anchored to the workspace, with no activation or input capture. Short
/// operations never construct this surface; the completion toast still runs.
pub(super) fn floating(
    display: &Display,
    meter: &Meter,
    controls: Div,
    w: &Window,
    p: Palette,
) -> AnyElement {
    let margin = px(16.);
    let anchor = point(
        w.viewport_size().width - margin,
        w.viewport_size().height - px(46.),
    );
    let card = div()
        .id("file-progress")
        .occlude()
        .flex()
        .flex_col()
        .w(px(448.).min(w.viewport_size().width - margin * 2.))
        .min_w_0()
        .shadow_lg()
        .rounded_xl()
        .bg(p.bg)
        .border_1()
        .border_color(p.edge)
        .text_color(p.ink)
        .text_size(px(BODY))
        .line_height(px(LINE))
        .child(div().p_4().child(display.render(meter, p)))
        .child(
            controls
                .border_t_1()
                .border_color(p.divider)
                .bg(p.chrome)
                .rounded_b_xl()
                .px_4()
                .py_2(),
        );
    deferred(
        anchored()
            .position(anchor)
            .anchor(Anchor::BottomRight)
            .snap_to_window_with_margin(px(8.))
            .child(card),
    )
    .with_priority(2)
    .into_any_element()
}

pub(super) fn control(id: &'static str, label: &'static str, p: Palette) -> Stateful<Div> {
    super::view::action(id, label, p, false)
        .cursor_default()
        .tab_index(0)
        .focus_visible(move |el| el.border_color(p.active))
}

#[cfg(test)]
mod tests {
    use super::{Display, Duration, Instant, Meter, duration, percentage};
    #[test]
    fn measured_rates_ignore_pauses_and_resets() {
        let start = Instant::now();
        let mut m = Meter::new(start, false);
        let d = Display {
            total: 12,
            done: 3,
            fraction: Some(0.25),
            ..Default::default()
        };
        for n in 1..=3 {
            m.sample(start + Duration::from_secs(n), n, n * 1024, false);
            if n < 3 {
                assert!(d.eta(&m).is_none())
            }
        }
        assert_eq!(m.smooth.items, 1.);
        assert_eq!(m.smooth.data, 1024.);
        assert!(d.eta(&m).unwrap().contains("0:09"));
        m.sample(start + Duration::from_secs(5), 4, 4096, true);
        m.sample(start + Duration::from_secs(12), 4, 4096, false);
        assert!(d.eta(&m).is_none());
        m.sample(start + Duration::from_secs(13), 5, 5120, false);
        assert_eq!(m.smooth.data, 1024.);
        m.sample(start + Duration::from_secs(14), 0, 0, false);
        assert!(m.samples.is_empty());
    }

    #[test]
    fn long_tasks_keep_bounded_samples_and_unknown_sizes_are_explicit() {
        let start = Instant::now();
        let mut meter = Meter::new(start, false);
        for n in 1..=400 {
            meter.sample(start + Duration::from_secs(n), n, n * 256, false);
        }
        assert!(meter.samples.len() <= super::HISTORY);
        assert_eq!(meter.samples.last().unwrap().0, 400);
        assert!(meter.samples.windows(2).all(|x| x[0].0 < x[1].0));
        let d = Display {
            partial: true,
            partial_done: true,
            total_bytes: Some(5000),
            ..Default::default()
        };
        assert!(!d.amount().unwrap().contains("0 B"));
        assert!(
            super::short_path(r"E:\Long project directory\long name\项目🚤\复制结果")
                .ends_with("复制结果")
        );
    }
    #[test]
    fn path_hint_preserves_the_last_folder() {
        assert_eq!(
            super::short_path(
                r"E:\too-long-parent-folder\generated-test-id-ff221100\Samples\复制结果"
            ),
            r"E:\…\Samples\复制结果"
        );
    }

    #[test]
    fn no_invented_size_or_early_completion() {
        let d = Display {
            partial: true,
            ..Default::default()
        };
        assert!(!d.amount().unwrap().contains("0 B"));
        assert_eq!(percentage(Some(1.)).unwrap(), "99%");
        assert!(percentage(None).is_none());
        assert!(percentage(Some(f32::NAN)).is_none());
        assert!(duration(f64::INFINITY).is_none());
    }
}
