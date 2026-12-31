//! Desktop-side weather interaction. Loading the popup or moving a widget
//! never initiates a request. Coordinates are the only forecast input.
use super::*;
use crate::weather::{self as data, Place};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

pub(super) const WIDTH: i32 = 376;
pub(super) const HEIGHT: i32 = 310;
pub(super) const MIN_W: i32 = 306;
pub(super) const MIN_H: i32 = 181;

impl View {
    fn weather_hours_visible(&self) -> bool {
        !self.weather_daily
            || self.art.as_ref().is_some_and(|a| {
                a.hits
                    .iter()
                    .any(|(_, h)| matches!(h, Hit::Tool(_, "weather-next" | "weather-prev")))
            })
    }
}

impl Scene {
    pub(super) fn redraw_weather(&mut self) {
        for spec in array(&self.data["layout"]["windows"]) {
            if data::is_widget(spec)
                && let Some(v) = self.views.get_mut(strval(spec, "id"))
            {
                v.art = None;
                self.redraw = true;
            }
        }
    }
    pub(super) fn start_weather(&mut self, path: &Path, proxy: &Proxy, online: bool) {
        let now = data::now();
        let Some(job) = self.weather.poll(now, !self.hidden()) else {
            return;
        };
        self.redraw_weather();
        let storage = path.to_owned();
        let target = proxy.clone();
        // Only a single short-lived job can be in flight. It doesn't hold
        // the desktop layout lock or the file listing queue.
        if thread::Builder::new()
            .name("fileskiff-weather".into())
            .spawn(move || {
                let result = job.perform(&storage, online);
                let _ = target.send_event(Signal::Weather(Box::new(result)));
            })
            .is_err()
        {
            self.weather.failed_to_start(now);
            self.redraw_weather();
        }
    }
    pub(super) fn weather_diagnostics(&self) -> Value {
        let cards = self
            .windows()
            .iter()
            .filter_map(|w| {
                let slot = self.weather.state(data::point(w)?)?;
                Some(
                    json!({"id":w["id"],"ready":slot.report.is_some(),"active":slot.busy,
                "error":slot.error.is_some(),"stale":slot.stale,"retrying":slot.retrying(),
                "failure":slot.error.map(|e|format!("{e:?}")),
                "daily":self.views.get(strval(w,"id")).is_some_and(|v|v.weather_daily),
                "page":self.views.get(strval(w,"id")).map_or(0,|v|v.weather_page),
                "items":slot.report.as_ref().map(|r|(r.hours.len(),r.days.len()))}),
                )
            })
            .collect::<Vec<_>>();
        json!({"cards":cards,"requests":self.weather.requests,"cacheHits":self.weather.cache_hits,"reads":self.weather.reads})
    }
    pub(super) fn choose_weather(&mut self, id: &str) {
        if self.visit.is_some()
            || self
                .waiting
                .values()
                .any(|r| matches!(r, Reply::Place(..) | Reply::Text(_)))
        {
            return;
        }
        let adding = id.is_empty();
        if adding
            && self.windows().iter().filter(|s| data::is_widget(s)).count() >= data::MAX_PLACES
        {
            self.note(t(
                "最多添加 8 个天气组件。",
                "You can add up to 8 weather widgets.",
            ));
            return;
        }
        let title = if adding {
            t("添加天气组件", "Add weather widget")
        } else {
            t("更换城市", "Change location")
        };
        let initial = strval(&self.spec(id)["place"], "name").to_owned();
        self.send(json!({"op":"prompt","weather":true,"title":title,"label":"","initial":initial,"language":i18n::tag()}),
            Reply::Place(id.to_string(),self.mouse));
    }
    pub(super) fn set_weather(&mut self, id: &str, at: (i32, i32), place: Place) {
        if self.visit.is_some() {
            return;
        }
        let Some(point) = place.point() else { return };
        if let Some(other) = self
            .windows()
            .iter()
            .find(|w| w["id"] != id && data::point(w) == Some(point))
        {
            let other = strval(other, "id").to_string();
            self.note(t(
                "桌面上已有这个地点的天气。",
                "This location is already on your desktop.",
            ));
            self.focus = Some(Hit::Header(other.clone()));
            self.reveal_for_key(&other);
            return;
        }
        let win = if id.is_empty() {
            if self.windows().iter().filter(|s| data::is_widget(s)).count() >= data::MAX_PLACES {
                return;
            }
            let index = self
                .screens
                .iter()
                .position(|m| m.area.contains(at.0, at.1))
                .unwrap_or_default();
            let Some(&monitor) = self.screens.get(index) else {
                return;
            };
            let pos = position(
                monitor,
                at,
                &self
                    .windows()
                    .iter()
                    .filter_map(|s| self.full_bounds(strval(s, "id")))
                    .chain(
                        self.grid
                            .assigned
                            .iter()
                            .filter_map(|(_, i)| self.grid.cells.get(*i).map(|(_, r)| *r)),
                    )
                    .collect::<Vec<_>>(),
            );
            let Some(list) = self.data["layout"]["windows"].as_array_mut() else {
                return;
            };
            let win = format!("weather-{}", crate::automation::unique());
            list.push(json!({
                "id":win,"kind":"weather","ids":[],"place":place,
                "board":monitor.fractions(pos,index),"opacity":board::DEFAULT_BACKGROUND_OPACITY,"autoFold":false
            }));
            win
        } else {
            let Some(spec) = self.spec_mut(id).filter(|s| data::is_widget(s)) else {
                return;
            };
            spec["place"] = json!(place);
            id.into()
        };
        self.views.remove(&win);
        self.reset_folders();
        self.selected.clear();
        self.anchor = None;
        self.focus = Some(Hit::Header(win.clone()));
        self.reveal_for_key(&win);
        self.invalidate(&win);
        self.save();
        if self.hidden() {
            self.note(t(
                "桌面已隐藏。右键选择「显示桌面图标」。",
                "The desktop is hidden. Right-click and choose Show desktop icons.",
            ));
        }
    }
    pub(super) fn weather_scroll(&mut self, id: &str, delta: i32) {
        let Some(v) = self.views.get_mut(id) else {
            return;
        };
        if !v.weather_hours_visible() {
            return;
        }
        v.weather_wheel = (v.weather_wheel + delta).clamp(-120, 120);
        if v.weather_wheel.abs() == 120 {
            let step = v.weather_wheel;
            v.weather_wheel = 0;
            self.weather_tool(
                id,
                if step > 0 {
                    "weather-prev"
                } else {
                    "weather-next"
                },
            );
        }
    }
    pub(super) fn weather_tool(&mut self, id: &str, name: &str) -> bool {
        if !data::is_widget(self.spec(id)) {
            return false;
        }
        match name {
            "location" if self.visit.is_none() => self.choose_weather(id),
            "refresh" => {
                if let Some(key) = data::point(self.spec(id))
                    && !self.weather.refresh(key, data::now())
                {
                    self.note(t(
                        "刚刚请求过天气，请稍后刷新。",
                        "Weather was just requested. Try again later.",
                    ));
                }
            }
            "daily" | "hourly" => {
                let v = self.views.entry(id.into()).or_default();
                v.weather_daily = name == "daily";
                v.weather_wheel = 0;
                if !v.weather_daily {
                    v.weather_page = 0
                }
                self.invalidate(id);
            }
            "weather-prev" | "weather-next" => {
                let last = data::point(self.spec(id))
                    .and_then(|k| self.weather.state(k))
                    .and_then(|s| s.report.as_ref())
                    .map_or(0, |r| r.hours.len().saturating_sub(1) / 6);
                let v = self.views.entry(id.into()).or_default();
                if !v.weather_hours_visible() {
                    return true;
                }
                let new = (if name == "weather-prev" {
                    v.weather_page.saturating_sub(1)
                } else {
                    v.weather_page + 1
                })
                .min(last);
                if new == v.weather_page {
                    return true;
                }
                v.weather_page = new;
                self.invalidate(id);
            }
            "source" => {
                if self.visit.is_some() {
                    self.dismiss_visit(false);
                }
                self.send(json!({"op":"weatherSource"}), Reply::Action);
            }
            _ => return false,
        }
        true
    }
    pub(super) fn weather_key(&mut self, k: u16, ctrl: bool) -> bool {
        let Some(id) = self
            .focus
            .as_ref()
            .map(Hit::window)
            .filter(|w| data::is_widget(self.spec(w)))
            .map(str::to_owned)
        else {
            return false;
        };
        match k {
            VK_F5 => {
                self.weather_tool(&id, "refresh");
            }
            VK_PRIOR | VK_NEXT => {
                self.reveal_for_key(&id);
                self.weather_tool(
                    &id,
                    if k == VK_PRIOR {
                        "weather-prev"
                    } else {
                        "weather-next"
                    },
                );
            }
            VK_LEFT | VK_RIGHT | VK_TAB => {
                self.reveal_for_key(&id);
                let daily = if k == VK_TAB {
                    !self.views.get(&id).is_some_and(|v| v.weather_daily)
                } else {
                    k == VK_RIGHT
                };
                self.weather_tool(&id, if daily { "daily" } else { "hourly" });
            }
            VK_SPACE | VK_RETURN => {
                self.reveal_for_key(&id);
                if k == VK_RETURN && ctrl {
                    self.weather_tool(&id, "source");
                }
            }
            VK_APPS if self.visit.is_none() => {
                self.menu(self.focus.clone(), self.mouse.0, self.mouse.1)
            }
            VK_ESCAPE => return false,
            _ => {}
        }
        true
    }
}

// Prefer a free area on the clicked monitor, avoiding the full footprint
// even of auto-folded boards. Never change another widget's coordinates.
fn position(m: Monitor, at: (i32, i32), used: &[Rect]) -> Rect {
    widget_position(m, at, used, WIDTH, HEIGHT)
}
pub(super) fn widget_position(
    m: Monitor,
    at: (i32, i32),
    used: &[Rect],
    width: i32,
    height: i32,
) -> Rect {
    let a = m.area;
    let pad = m.px(16);
    let base = Rect {
        x: at.0 - pad,
        y: at.1 - pad,
        w: m.px(width),
        h: m.px(height),
    }
    .clip(a);
    let mut best = (i64::MAX, i64::MAX, base);
    for y in -1..=6 {
        for x in 0..=8 {
            let r = if y < 0 {
                base
            } else {
                Rect {
                    x: a.x + pad + ((a.w - base.w - pad * 2) * x) / 8,
                    y: a.y + pad + ((a.h - base.h - pad * 2) * y) / 6,
                    ..base
                }
                .clip(a)
            };
            let overlap = used
                .iter()
                .map(|u| {
                    let w =
                        (i32::min(r.x + r.w, u.x + u.w + pad) - i32::max(r.x, u.x - pad)).max(0);
                    let h =
                        (i32::min(r.y + r.h, u.y + u.h + pad) - i32::max(r.y, u.y - pad)).max(0);
                    i64::from(w) * i64::from(h)
                })
                .sum();
            let distance = i64::from(r.x - base.x).pow(2) + i64::from(r.y - base.y).pow(2);
            if (overlap, distance) < (best.0, best.1) {
                best = (overlap, distance, r);
            }
            if y < 0 {
                break;
            }
        }
    }
    best.2
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_weather_stays_expanded_and_custom_fold_is_per_widget() {
        let (tx, _rx) = std::sync::mpsc::sync_channel(8);
        let mut scene = Scene::new(tx, true, 0, None);
        scene.screens.push(Monitor {
            area: Rect {
                x: 0,
                y: 0,
                w: 1600,
                h: 900,
            },
            scale: 1.,
        });
        scene.data = json!({"layout":{"windows":[]}, "groups":[]});
        let city = |name: &str, latitude: f64| Place {
            name: name.into(),
            area: String::new(),
            latitude,
            longitude: 120.,
        };
        scene.set_weather("", (200, 200), city("First", 30.));
        let id = strval(&scene.windows()[0], "id").to_owned();
        assert_eq!(scene.spec(&id)["autoFold"], false);
        assert_ne!(scene.spec(&id)["windowLocked"], true);
        scene.release_keyboard();
        let start = Instant::now();
        scene.tick_fold(start);
        scene.tick_fold(start + Duration::from_secs(2));
        assert!(!scene.folded(&id));
        scene.toggle_fold(&id);
        assert!(scene.folded(&id));
        scene.set_weather(&id, (200, 200), city("Changed", 31.));
        assert_eq!(scene.spec(&id)["autoFold"], true);
        scene.set_weather("", (820, 240), city("Second", 32.));
        assert_eq!(scene.windows()[1]["autoFold"], false);
        assert_eq!(scene.spec(&id)["autoFold"], true);
    }
    #[test]
    fn placement_handles_top_taskbars_negative_coordinates_and_overlapping_boards() {
        for scale in [1.0, 1.25, 1.5, 2.] {
            let a = Rect {
                x: -1920,
                y: 48,
                w: 1920,
                h: 1024,
            };
            let m = Monitor { area: a, scale };
            let occupied = Rect {
                x: -1920,
                y: 48,
                w: 880,
                h: 1024,
            };
            let card = position(m, (-1700, 95), &[occupied]);
            assert!(!occupied.intersects(card));
            assert_eq!(card, card.clip(a));
            assert_eq!(card.h, m.px(HEIGHT));
            let small = Monitor {
                area: Rect {
                    x: 0,
                    y: 0,
                    w: 436,
                    h: 275,
                },
                scale,
            };
            let cramped = position(small, (435, 270), &[small.area]);
            assert_eq!(cramped, cramped.clip(small.area));
        }
    }
}
