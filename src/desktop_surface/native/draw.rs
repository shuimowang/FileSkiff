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
fn drag_label(screen: Monitor, mouse: (i32, i32), count: usize, accepted: bool) -> Option<Layer> {
    let a = screen.area;
    let h = screen.px(32);
    let font = screen.px(13);
    let gap = screen.px(12);
    let w = screen.px(82).min(a.w);
    let mut p = Painter::new(w, h)?;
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
        &count.max(1).to_string(),
        true,
        true,
    );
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
    pub(super) fn paint(&mut self, canvas: &Canvas) -> Result<()> {
        if self.hidden() || self.screens.is_empty() || self.data.is_null() {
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
        let loose = array(&desktop["items"]);
        let files: HashMap<&str, &Value> = loose
            .iter()
            .map(|item| (strval(item, "id"), item))
            .collect();
        let mut ids = Vec::with_capacity(loose.len() + 1);
        ids.extend(loose.iter().map(|i| strval(i, "id").to_owned()));
        ids.push(BIN.into());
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
            if id.is_empty() {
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
                if members.is_empty() {
                    continue;
                }
                let style = self.effective_spec(spec);
                let v = self.views.entry(id.into()).or_default();
                let out = board::render(
                    &style,
                    &members,
                    bounds,
                    scale,
                    strval(spec, "selectedGroupId"),
                    v.scroll,
                    &v.query,
                    &self.selected,
                    self.hover.as_ref(),
                    self.drop.as_ref(),
                    &self.icons.images,
                )
                .ok_or_else(msg_error)?;
                v.scroll = v.scroll.clamp(0, out.max_scroll);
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
        let screen = self
            .screens
            .iter()
            .find(|s| s.area.contains(self.mouse.0, self.mouse.1))
            .copied()
            .unwrap_or(self.screens[0]);
        if let Some((message, deadline)) = &self.notice
            && Instant::now() < *deadline
            && let Some(layer) = notice(screen, message)
        {
            layers.push(layer);
        }
        if self.dragging
            && self.band.is_none()
            && matches!(
                self.pressed.as_ref().and_then(|p| p.hit.as_ref()),
                Some(Hit::Item(..))
            )
            && let Some(layer) =
                drag_label(screen, self.mouse, self.selected.len(), self.drop.is_some())
        {
            layers.push(layer);
        }
        let band = self
            .band
            .map(|r| [r.x, r.y, r.x.saturating_add(r.w), r.y.saturating_add(r.h)]);
        canvas.paint_native(layers, board_items, board_resolved, resolved, band)?;
        self.page = grid.page;
        self.grid = grid;
        self.tiles = cache;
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
