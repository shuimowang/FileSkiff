use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Rect {
    pub(super) fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn clip(self, s: Self) -> Self {
        let w = self.w.min(s.w).max(1);
        let h = self.h.min(s.h).max(1);
        Rect {
            x: self.x.clamp(s.x, s.x + s.w - w),
            y: self.y.clamp(s.y, s.y + s.h - h),
            w,
            h,
        }
    }
    pub fn between(a: (i32, i32), b: (i32, i32)) -> Self {
        Self {
            x: a.0.min(b.0),
            y: a.1.min(b.1),
            w: (a.0 - b.0).abs() + 1,
            h: (a.1 - b.1).abs() + 1,
        }
    }
    pub fn intersects(self, b: Self) -> bool {
        self.x < b.x + b.w && self.y < b.y + b.h && self.x + self.w > b.x && self.y + self.h > b.y
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Monitor {
    pub area: Rect,
    pub scale: f32,
}
impl Monitor {
    pub fn px(&self, x: i32) -> i32 {
        (x as f32 * self.scale).round() as i32
    }
    pub fn cell(&self, size: &str) -> (i32, i32, i32) {
        let (w, h, i) = match size {
            "small" => (76, 70, 32),
            "large" => (110, 116, 72),
            _ => (82, 90, 48),
        };
        (self.px(w), self.px(h), self.px(i))
    }
    pub fn panel(&self, spec: &Value) -> Rect {
        let a = self.area;
        let b = &spec["board"];
        let dim = |key: &str, max: i32, def: f64| {
            (b[key].as_f64().unwrap_or(def).clamp(0., 1.) * f64::from(max)).round() as i32
        };
        let (w, h) = if let Some((width, height, min_w, min_h)) = super::widgets::dimensions(spec) {
            let weather_dim = |key: &str, avail: i32, default: i32, min: i32| {
                let n = if b[key].is_number() {
                    dim(key, avail, 0.)
                } else {
                    self.px(default)
                };
                n.max(self.px(min)).min(avail)
            };
            (
                weather_dim("w", a.w, width, min_w),
                weather_dim("h", a.h, height, min_h),
            )
        } else {
            (
                dim("w", a.w, 0.54).max(self.px(380)).min(a.w),
                dim("h", a.h, 0.48).max(self.px(206)).min(a.h),
            )
        };
        let x = if b["x"].is_number() {
            dim("x", a.w, 0.)
        } else {
            a.w - w - self.px(20)
        };
        let y = dim("y", a.h, 0.04);
        Rect {
            x: a.x + x,
            y: a.y + y,
            w,
            h,
        }
        .clip(a)
    }
    pub fn fractions(&self, r: Rect, screen: usize) -> Value {
        let a = self.area;
        let r = r.clip(a);
        json!({"x":f64::from(r.x-a.x)/f64::from(a.w),"y":f64::from(r.y-a.y)/f64::from(a.h),
            "w":f64::from(r.w)/f64::from(a.w),"h":f64::from(r.h)/f64::from(a.h),"screen":screen})
    }
}

pub(super) fn displays(geometry: &Value, hwnd: isize) -> Vec<Monitor> {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
        UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    };
    geometry["monitors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let m = &s["work"];
            let area = Rect {
                x: m["x"].as_i64()? as i32,
                y: m["y"].as_i64()? as i32,
                w: m["width"].as_i64()? as i32,
                h: m["height"].as_i64()? as i32,
            };
            if area.w <= 0 || area.h <= 0 {
                return None;
            }
            let mut pt = POINT {
                x: area.x + area.w / 2,
                y: area.y + area.h / 2,
            };
            let mut x = 96;
            let mut y = 96;
            unsafe {
                ClientToScreen(hwnd as _, &mut pt);
                let _ = GetDpiForMonitor(
                    MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST),
                    MDT_EFFECTIVE_DPI,
                    &mut x,
                    &mut y,
                );
            }
            Some(Monitor {
                area,
                scale: (x as f32 / 96.).clamp(0.75, 5.),
            })
        })
        .collect()
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Spot {
    pub screen: usize,
    pub col: i32,
    pub row: i32,
}
pub(super) struct Grid {
    pub cells: Vec<(Spot, Rect)>,
    pub assigned: Vec<(String, usize)>,
    pub page: usize,
    pub pages: usize,
}
impl Grid {
    pub fn new(
        screens: &[Monitor],
        ids: Vec<String>,
        spots: &Value,
        size: &str,
        page: usize,
    ) -> Self {
        let mut cells = vec![];
        for (i, m) in screens.iter().enumerate() {
            let (w, h, _) = m.cell(size);
            let a = m.area;
            for col in 0..((a.w - m.px(4)) / w).max(1) {
                for row in 0..((a.h - m.px(4)) / h).max(1) {
                    let cell = Rect {
                        x: a.x + m.px(3) + col * w,
                        y: a.y + m.px(3) + row * h,
                        w: w - m.px(4),
                        h: h - m.px(3),
                    };
                    cells.push((
                        Spot {
                            screen: i,
                            col,
                            row,
                        },
                        cell,
                    ));
                }
            }
        }
        let count = cells.len().max(1);
        let pages = ids.len().div_ceil(count).max(1);
        let page = page.min(pages - 1);
        let mut used = HashSet::new();
        let mut assigned = vec![];
        let mut other = vec![];
        for id in ids.into_iter().skip(page * count).take(count) {
            let saved = &spots[&id];
            if let Some(idx) = cells.iter().position(|(s, _)| {
                saved["screen"] == s.screen && saved["col"] == s.col && saved["row"] == s.row
            }) && used.insert(idx)
            {
                assigned.push((id, idx))
            } else {
                other.push(id)
            }
        }
        assigned.extend(
            other
                .into_iter()
                .zip((0..cells.len()).filter(|i| !used.contains(i))),
        );
        Self {
            cells,
            assigned,
            page,
            pages,
        }
    }
    pub fn moved(
        &self,
        spots: &Value,
        selected: &HashSet<String>,
        anchor: &str,
        point: (i32, i32),
    ) -> Option<Value> {
        let start = self.assigned.iter().find(|(id, _)| id == anchor)?.1;
        let src = self.cells[start].0;
        let dest = self
            .cells
            .iter()
            .min_by_key(|(_, r)| {
                let dx = i64::from(point.0 - r.x - r.w / 2);
                let dy = i64::from(point.1 - r.y - r.h / 2);
                dx * dx + dy * dy
            })?
            .0;
        if src == dest {
            return None;
        }
        let mut result = if spots.is_object() {
            spots.clone()
        } else {
            json!({})
        };
        let mut used = HashSet::new();
        let mut displaced = vec![];
        let moving = |id: &str| selected.contains(id) || id == anchor;
        for (id, at) in self.assigned.iter().filter(|(id, _)| moving(id)) {
            let prev = self.cells[*at].0;
            let target = Spot {
                screen: dest.screen,
                col: prev.col + dest.col - src.col,
                row: prev.row + dest.row - src.row,
            };
            if let Some(n) = self.cells.iter().position(|(s, _)| *s == target)
                && used.insert(n)
            {
                write_spot(&mut result, id, target)
            } else {
                displaced.push(id)
            }
        }
        for (id, at) in self.assigned.iter().filter(|(id, _)| !moving(id)) {
            // A fallback cell on a temporarily smaller desktop isn't a new
            // preference. Only persist deliberate moves or actual displacements.
            if !used.insert(*at) {
                displaced.push(id)
            }
        }
        for id in displaced {
            let free = self
                .assigned
                .iter()
                .map(|(_, i)| *i)
                .chain(0..self.cells.len())
                .find(|at| !used.contains(at))?;
            used.insert(free);
            write_spot(&mut result, id, self.cells[free].0)
        }
        Some(result)
    }
}
fn write_spot(result: &mut Value, id: &str, p: Spot) {
    result[id] = json!({"screen":p.screen,"col":p.col,"row":p.row});
}

#[cfg(test)]
mod tests {
    use super::{Grid, Monitor, Rect, json};
    #[test]
    fn two_monitor_move_swaps_and_keeps_normalized_bounds() {
        let screen = Monitor {
            area: Rect {
                x: 0,
                y: 0,
                w: 960,
                h: 640,
            },
            scale: 1.,
        };
        let right = Monitor {
            area: Rect {
                x: 960,
                y: 25,
                w: 1400,
                h: 750,
            },
            scale: 1.5,
        };
        let screens = [screen, right];
        let r = Rect {
            x: 1007,
            y: 56,
            w: 993,
            h: 440,
        };
        assert_eq!(right.panel(&json!({"board":right.fractions(r,1)})), r);
        let prior = json!({"b":{"screen":1,"col":0,"row":0}});
        let g = Grid::new(&screens, vec!["a".into(), "b".into()], &prior, "medium", 0);
        let after = g
            .moved(&prior, &["a".into()].into(), "a", (1015, 90))
            .unwrap();
        assert_eq!(after["a"]["screen"], 1);
        assert_eq!(after["b"]["screen"], 0);
    }
    #[test]
    fn moving_a_neighbour_does_not_commit_fallback_cells() {
        let monitor = Monitor {
            area: Rect {
                x: 0,
                y: 0,
                w: 900,
                h: 680,
            },
            scale: 1.,
        };
        let saved = json!({"a":{"screen":1,"col":0,"row":0},"b":{"screen":0,"col":1,"row":0},
                         "c":{"screen":0,"col":1,"row":1},"d":{"screen":0,"col":0,"row":99}});
        let ids = || ["a", "b", "c", "d"].map(String::from).to_vec();
        let grid = Grid::new(&[monitor], ids(), &saved, "medium", 0);
        let (_, cell) = grid
            .cells
            .iter()
            .find(|(s, _)| s.col == 2 && s.row == 0)
            .unwrap();
        let moved = grid
            .moved(
                &saved,
                &["b".into()].into(),
                "b",
                (cell.x + cell.w / 2, cell.y + cell.h / 2),
            )
            .unwrap();
        assert_eq!(moved["b"]["col"], 2);
        for key in ["a", "c", "d"] {
            assert_eq!(saved[key], moved[key]);
        }
        let restored = Grid::new(&[monitor, monitor], ids(), &moved, "medium", 0);
        let index = restored
            .assigned
            .iter()
            .find(|(id, _)| id == "a")
            .unwrap()
            .1;
        assert_eq!(restored.cells[index].0.screen, 1);
    }
    #[test]
    fn unplugged_display_never_leaves_an_unreachable_board() {
        let m = Monitor {
            area: Rect {
                x: 0,
                y: 36,
                w: 800,
                h: 560,
            },
            scale: 1.25,
        };
        let r = m.panel(&json!({"board":{"screen":7,"x":0.99,"y":0.99,"w":0.8,"h":0.8}}));
        assert!(r.x >= 0 && r.x + r.w <= 800 && r.y >= 36 && r.y + r.h <= 596);
    }
}
