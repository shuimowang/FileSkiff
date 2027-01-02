//! Compose immutable icon and board layers in desktop client coordinates.
//! Front-to-back input dispatch consumes the reverse of this draw order.
use super::*;

pub(super) struct Cached {
    bitmap: Bitmap,
    source: Option<Bitmap>,
    label: String,
    width: i32,
    height: i32,
    edge: i32,
    scale: f32,
    flags: [bool; 4],
}
fn same_image(a: Option<&Bitmap>, b: Option<&Bitmap>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.same_pixels(b),
        (None, None) => true,
        _ => false,
    }
}
fn desktop_tile(
    previous: Option<Cached>,
    item: &Value,
    r: Rect,
    dpi: f32,
    edge: i32,
    image: Option<&Bitmap>,
    flags: [bool; 4],
) -> Option<Cached> {
    let label = strval(item, "title");
    if let Some(old) = previous
        && old.width == r.w
        && old.height == r.h
        && old.edge == edge
        && old.scale == dpi
        && old.flags == flags
        && old.label == label
        && same_image(old.source.as_ref(), image)
    {
        return Some(old);
    }
    let bitmap = tiles::tile(item, r, dpi, edge, image, flags[0], flags[1], flags[2])?;
    Some(Cached {
        bitmap,
        source: image.cloned(),
        label: label.to_owned(),
        width: r.w,
        height: r.h,
        edge,
        scale: dpi,
        flags,
    })
}

fn translate_hits(hits: &mut [(Rect, Hit)], dx: i32, dy: i32) {
    if (dx, dy) == (0, 0) {
        return;
    }
    for (r, _) in hits {
        r.x = r.x.saturating_add(dx);
        r.y = r.y.saturating_add(dy);
    }
}
fn notice(screen: Monitor, text: &str) -> Option<Layer> {
    let a = screen.area;
    let h = screen.px(42);
    let w = screen.px(520).min(a.w - screen.px(32));
    let font = screen.px(14);
    let margin = screen.px(16);
    let mut p = Painter::new(w, h)?;
    let width = (p.measure(text, font, false) + 2 * margin).clamp(screen.px(80).min(w), w);
    let l = (w - width) / 2;
    let r = screen.px(10);
    p.round(l, 0, width, h, r, 0xf5151e2a);
    p.outline(l, 0, width, h, r, 0x806edbcc);
    p.text(
        l + margin,
        0,
        width - 2 * margin,
        h,
        font,
        0xfff5f9fe,
        text,
        false,
        true,
    );
    let x = a.x + (a.w - w) / 2;
    let y = a.y + a.h - h - screen.px(28);
    Some(Layer::new(x, y, p.finish(), true))
}
fn drag_label(
    screen: Monitor,
    mouse: (i32, i32),
    action: &str,
    count: usize,
    accepted: bool,
    hits: &[(Rect, Hit)],
) -> Option<Layer> {
    let a = screen.area;
    let h = screen.px(32);
    let font = screen.px(13);
    let gap = screen.px(12);
    let text = format!("{action} · {}", count.max(1));
    let mut p = Painter::new(screen.px(210).min(a.w), h)?;
    let w = (h + p.measure(&text, font, true) + gap)
        .clamp(screen.px(92).min(a.w), screen.px(210).min(a.w));
    let r = screen.px(8);
    let color = if accepted { 0xff87f5df } else { 0xffe5edf8 };
    p.round(0, 0, w, h, r, 0xec102332);
    p.outline(0, 0, w, h, r, 0x66beede9);
    p.symbol(
        0,
        0,
        h,
        h,
        font,
        color,
        if accepted { "\u{e73e}" } else { "\u{e8c8}" },
    );
    p.text(
        h,
        0,
        w - h - gap / 2,
        h,
        font,
        0xfff6fffe,
        &text,
        true,
        true,
    );
    // Keep the target name readable. A wide list row may need the badge
    // above or below it, while an icon usually has space on either side.
    if let Some((item, Hit::Item(..) | Hit::Branch(_, _, Some(_)))) = hits
        .iter()
        .rev()
        .find(|(r, _)| r.contains(mouse.0, mouse.1))
        && let Some(at) = item_tip::place(screen, *item, mouse, w, h, hits)
    {
        return Some(Layer::new(at.x, at.y, p.finish(), true));
    }
    let mut x = mouse.0 + gap;
    let mut y = mouse.1 + gap;
    if x + w > a.x + a.w {
        x = mouse.0 - w - gap;
    }
    if y + h > a.y + a.h {
        y = mouse.1 - h - gap;
    }
    Some(Layer::new(x.max(a.x), y.max(a.y), p.finish(), true))
}
impl Scene {
    fn tool_hint(&self, win: &str, key: &str, anchor: Rect, screen: Monitor) -> Option<Layer> {
        let pin = self.pin(self.active(win));
        let minutes = widgets::preset(key).map(u64::from).or_else(|| {
            (key == "timer-repeat")
                .then(|| self.spec(win)["durationMinutes"].as_u64())
                .flatten()
        });
        let timer_hint;
        let text = if let Some(n) = minutes {
            timer_hint = crate::i18n::fmt!("开始 {n} 分钟倒计时","Start a {n}-minute timer";n);
            timer_hint.as_str()
        } else {
            match key {
                "back-widget" => t("上一个组件", "Previous widget"),
                "next-widget" => t("下一个组件", "Next widget"),
                "close" if self.visit.is_some() => t("收起", "Dismiss"),
                "fold" if self.spec(win)["autoFold"] == true => t("保持展开", "Keep expanded"),
                "fold" => t("自动折叠", "Auto-collapse"),
                "next-page" => t("下一页", "Next page"),
                "prev-page" => t("上一页", "Previous page"),
                "more" => t("更多", "More"),
                "activity-folder" => t(
                    "选择文件夹，未监控的目录会添加静默规则",
                    "Choose a folder. New folders get a silent rule.",
                ),
                "monitor" => t("文件夹监控", "Folder monitor"),
                "rule-source" => t("切换监控规则", "Switch monitor rule"),
                "shelf-paste" => t("从剪贴板添加", "Add from clipboard"),
                "deadline" | "timer-reset" => t("设置倒计时…", "Set countdown…"),
                "close" if pin => t("取消固定搜索", "Unpin search"),
                "close" => t("关闭组件", "Close widget"),
                "search" if pin => t("筛选当前页", "Filter this page"),
                "search" => t("搜索当前组件", "Search this widget"),
                "settings" => t("布局与外观", "Layout and appearance"),
                "add" => t("添加文件夹标签页", "Add folder tab"),
                "refresh" => t("刷新", "Refresh"),
                "source" => t("查看天气数据来源", "View weather data source"),
                "location" => t("更换城市", "Change location"),
                "hourly" => t("逐小时预报", "Hourly forecast"),
                "daily" => t("七天预报", "7-day forecast"),
                "weather-prev" => t("上一个时段", "Previous hours"),
                "weather-next" => t("下一个时段", "Next hours"),
                _ => return None,
            }
        };
        let key = match key {
            "back-widget" => "Ctrl+Shift+←",
            "next-widget" => "Ctrl+Shift+→",
            "close" if self.visit.is_some() => "Esc",
            "next-page" => "Ctrl+PgDn",
            "prev-page" => "Ctrl+PgUp",
            "refresh" => "F5",
            "shelf-paste" => "Ctrl+V",
            "source" => "Ctrl+Enter",
            "daily" => "→",
            "weather-prev" => "PgUp",
            "weather-next" => "PgDn",
            "hourly" => "←",
            "search" => "Ctrl+F",
            _ => "",
        };
        let text = if key.is_empty() {
            text.into()
        } else {
            format!("{text}   {key}")
        };
        let h = screen.px(30);
        let font = screen.px(12);
        let w =
            (Painter::new(1, 1)?.measure(&text, font, false) + screen.px(22)).min(screen.area.w);
        let gap = screen.px(4);
        let y = if anchor.y + anchor.h + gap + h <= screen.area.y + screen.area.h {
            anchor.y + anchor.h + gap
        } else {
            anchor.y - gap - h
        };
        let r = Rect {
            x: anchor.x + (anchor.w - w) / 2,
            y,
            w,
            h,
        }
        .clip(screen.area);
        let mut p = Painter::new(r.w, r.h)?;
        p.round(0, 0, r.w, r.h, screen.px(7), 0xff000000 | board::DEEP);
        p.outline(0, 0, r.w, r.h, screen.px(7), board::HAIRLINE);
        p.text(0, 0, r.w, r.h, font, board::INK, &text, false, true);
        Some(Layer::new(r.x, r.y, p.finish(), true))
    }
    pub(super) fn paint(&mut self, canvas: &Canvas) -> Result<()> {
        if self.visit.as_ref().is_some_and(|v| v.board.is_empty()) {
            return self.empty_visit(canvas);
        }
        if self.hidden() || self.screens.is_empty() || self.data.is_null() {
            self.cancel_item_tip();
            canvas.paint_native(vec![], 0, 0, 0, None)?;
            self.tiles.clear();
            for v in self.views.values_mut() {
                v.art = None
            }
            self.hits.clear();
            self.board_items = 0;
            self.board_resolved = 0;
            self.desk_resolved = 0;
            self.redraw = false;
            return Ok(());
        }
        let layout = &self.data["layout"];
        let size = strval(layout, "desktopSize");
        let groups: HashMap<&str, &Value> = array(&self.data["groups"])
            .iter()
            .map(|g| (strval(g, "id"), g))
            .collect();
        let desktop = groups.get(DESK).copied().unwrap_or(&Value::Null);
        let loose = if self.visit.is_none() {
            array(&desktop["items"])
        } else {
            &[]
        };
        let files: HashMap<&str, &Value> = loose
            .iter()
            .map(|item| (strval(item, "id"), item))
            .collect();
        let mut ids = Vec::with_capacity(loose.len() + 1);
        ids.extend(loose.iter().map(|i| strval(i, "id").to_owned()));
        if self.visit.is_none() {
            ids.push(BIN.into())
        }
        let grid = Grid::new(&self.screens, ids, &layout["spots"], size, self.page);
        let mut layers = Vec::with_capacity(grid.assigned.len() + self.views.len() + 2);
        let mut hits = Vec::with_capacity(grid.assigned.len());
        let mut visible = Vec::with_capacity(grid.assigned.len());
        let mut cache = HashMap::with_capacity(grid.assigned.len());
        let mut resolved = 0;
        for (id, index) in &grid.assigned {
            let Some(&(spot, area)) = grid.cells.get(*index) else {
                continue;
            };
            let monitor = self.screens[spot.screen];
            let (_, _, edge) = monitor.cell(size);
            let item = if id == BIN {
                &self.bin
            } else {
                let Some(row) = files.get(id.as_str()) else {
                    continue;
                };
                *row
            };
            let path = if id == BIN { BIN } else { strval(item, "path") };
            if !path.is_empty() && id != BIN {
                visible.push(path.to_owned());
            }
            let image = self.icons.images.get(path);
            if image.is_some() {
                resolved += 1;
            }
            let hit = Hit::Item(String::new(), DESK.into(), id.clone());
            let flags = [
                self.hover.as_ref() == Some(&hit),
                self.selected.contains(id),
                self.drop.as_ref() == Some(&hit),
                item["isDir"] == true,
            ];
            let entry = desktop_tile(
                self.tiles.remove(id),
                item,
                area,
                monitor.scale,
                edge,
                image,
                flags,
            )
            .ok_or_else(msg_error)?;
            layers.push(Layer::new(area.x, area.y, entry.bitmap.clone(), false));
            cache.insert(id.clone(), entry);
            hits.push((area, hit));
        }
        let mut board_items = 0;
        let mut board_resolved = 0;
        for spec in array(&layout["windows"]) {
            let id = strval(spec, "id");
            if id.is_empty() || self.visit.as_ref().is_some_and(|v| v.board != id) {
                continue;
            }
            let (bounds, scale) = self.panel_bounds(spec);
            // A pure move reuses the pixels. Make hit boxes follow the exact
            // same translation, independently of the client's input scale.
            let needs = self.views.get(id).is_none_or(|v| {
                v.art.is_none() || v.bounds.w != bounds.w || v.bounds.h != bounds.h
            });
            if needs {
                let members: Vec<_> = array(&spec["ids"])
                    .iter()
                    .filter_map(|v| groups.get(v.as_str()?).copied())
                    .collect();
                let weather = crate::weather::point(spec);
                if members.is_empty() && weather.is_none() && !desktop_data::utility_card(spec) {
                    continue;
                }
                let mut style = self.effective_spec(spec);
                if spec["kind"] == "activity" {
                    style["stateLabel"] = self.feed.badge(id).into();
                    if let Some(rule) = self.feed.rule(id) {
                        style["path"] = rule["folder"].clone();
                        style["recursive"] = rule["recursive"].clone();
                    } else if let Some(rule) = self.feed.single_rule(id) {
                        style["onlyFolder"] = rule["folder"].clone();
                    }
                }
                let v = self.views.entry(id.into()).or_default();
                let out = if widgets::time_card(spec) {
                    board::render_time(&style, bounds, scale, self.hover.as_ref(), &self.activity)
                } else if widgets::collection(spec) {
                    let (rows, status) = if spec["kind"] == "shelf" {
                        (self.stash.rows(), "")
                    } else {
                        (self.feed.rows(id), self.feed.status(id))
                    };
                    board::render_collection(
                        &style,
                        rows,
                        status,
                        bounds,
                        scale,
                        v.scroll,
                        &self.selected,
                        self.hover.as_ref(),
                        self.drop.as_ref(),
                        &self.icons.images,
                        &self.activity,
                    )
                } else if let Some(key) = weather {
                    board::render_weather(
                        &style,
                        bounds,
                        scale,
                        self.hover.as_ref(),
                        self.weather.state(key),
                        (v.weather_daily, v.weather_page),
                        &self.activity,
                    )
                } else {
                    board::render(
                        &style,
                        &members,
                        bounds,
                        scale,
                        strval(&style, "selectedGroupId"),
                        v.scroll,
                        &v.query,
                        &self.selected,
                        self.hover.as_ref(),
                        self.drop.as_ref(),
                        &self.icons.images,
                        &self.activity,
                    )
                }
                .ok_or_else(msg_error)?;
                if bounds.h > board::header_height(scale) {
                    v.scroll = v.scroll.clamp(0, out.max_scroll);
                }
                v.art = Some(out);
                v.bounds = bounds;
            }
            let Some(v) = self.views.get_mut(id) else {
                continue;
            };
            let Some(out) = v.art.as_mut() else { continue };
            translate_hits(&mut out.hits, bounds.x - v.bounds.x, bounds.y - v.bounds.y);
            v.bounds = bounds;
            board_items += out.visible.len();
            board_resolved += out.resolved;
            visible.extend(out.visible.iter().cloned());
            hits.extend(out.hits.iter().cloned());
            layers.push(Layer::new(bounds.x, bounds.y, out.bitmap.clone(), true));
        }
        self.paint_folders(&mut layers, &mut hits)?;
        let screen = self
            .screens
            .iter()
            .find(|s| s.area.contains(self.mouse.0, self.mouse.1))
            .copied()
            .unwrap_or(self.screens[0]);
        if let Some(layer) = self.item_tip_layer(&hits, screen) {
            layers.push(layer);
        }
        if let Some(h @ Hit::Tool(win, tool)) = self.hover.as_ref()
            && self.hint_at.is_none()
            && !self.dragging
            && !self.foreign
            && self.pressed.is_none()
            && let Some((anchor, _)) = hits.iter().find(|(_, hit)| hit == h)
            && let Some(layer) = self.tool_hint(win, tool, *anchor, screen)
        {
            layers.push(layer)
        }
        if let Some((message, deadline)) = &self.notice
            && Instant::now() < *deadline
            && let Some(layer) = notice(screen, message)
        {
            layers.push(layer);
        }
        if let Some((action, count, accepted)) = self.drag_hint()
            && let Some(layer) = drag_label(screen, self.mouse, action, count, accepted, &hits)
        {
            layers.push(layer);
        }
        let band = self
            .band
            .map(|r| [r.x, r.y, r.x.saturating_add(r.w), r.y.saturating_add(r.h)]);
        canvas.paint_native(layers, board_items, board_resolved, resolved, band)?;
        if self.visit.is_none() {
            self.page = grid.page;
            self.grid = grid;
            self.tiles = cache;
        }
        self.hits = hits;
        self.board_items = board_items;
        self.board_resolved = board_resolved;
        self.desk_resolved = resolved;
        self.redraw = false;
        self.request_art(visible);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Hit, Painter, Rect, desktop_tile, json, translate_hits};
    #[test]
    fn reuses_pixels_when_moved_but_invalidates_selection() {
        let rect = Rect {
            x: 2,
            y: 3,
            w: 82,
            h: 90,
        };
        let shifted = Rect {
            x: 85,
            y: 3,
            ..rect
        };
        let icon = Painter::new(32, 32).unwrap().finish();
        let bits = [false; 4];
        let item = json!({"id":"a","title":"示例.txt"});
        let one = desktop_tile(None, &item, rect, 1., 48, Some(&icon), bits).unwrap();
        let image = one.bitmap.clone();
        let two = desktop_tile(Some(one), &item, shifted, 1., 48, Some(&icon), bits).unwrap();
        assert!(image.same_pixels(&two.bitmap));
        let selected = desktop_tile(
            Some(two),
            &item,
            shifted,
            1.,
            48,
            Some(&icon),
            [false, true, false, false],
        )
        .unwrap();
        assert!(!image.same_pixels(&selected.bitmap));
        let mut regions = [(rect, Hit::Header("board".into()))];
        translate_hits(&mut regions, 83, 0);
        assert_eq!(regions[0].0, shifted);
    }
}
