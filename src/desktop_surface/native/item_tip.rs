//! A non-activating, non-interactive layer on the existing desktop canvas.
//! Only arm the dwell timer when an item changes. Keep one bitmap and at
//! most one optional link lookup in flight. Normal files need no I/O.
use super::*;
use crate::infotip::wrap;
use board::{DEEP, HAIRLINE, INK, MINT, SUB};

pub(super) const DWELL: Duration = Duration::from_millis(500);
pub(super) struct Card {
    hit: Hit,
    source: Rect,
    name: String,
    path: String,
    size: Option<u64>,
    modified: Option<i64>,
    folder: bool,
    details: Vec<(&'static str, String)>,
    target: Option<String>,
    wants_link: bool,
    ticket: Option<u64>,
    painted: Option<(Rect, Layer)>,
}
impl Scene {
    pub(super) fn check_item_tip(&mut self) {
        let Some(card) = &self.item_tip else { return };
        let Hit::Item(_, group, id) = &card.hit else {
            return;
        };
        let current = array(&self.group(group)["items"])
            .iter()
            .find(|row| row["id"] == *id);
        if current.is_none_or(|v| {
            v["path"] != card.path
                || v["size"].as_u64() != card.size
                || v["modified"].as_i64() != card.modified
                || v["isDir"] != card.folder
        }) {
            self.cancel_item_tip();
            self.hover = None;
        }
    }
    pub(super) fn cancel_item_tip(&mut self) {
        if !matches!(self.hover, Some(Hit::Tool(..))) {
            self.hint_at = None
        }
        if self.item_tip.take().is_some() {
            self.redraw = true
        }
    }

    pub(super) fn begin_item_tip(&mut self) {
        if !self.tips_enabled
            || self.hidden()
            || self.preview
            || self.pressed.is_some()
            || self.dragging
            || self.foreign
        {
            return;
        }
        let Some(h) = &self.hover else { return };
        let Some((anchor, actual)) = self
            .hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(self.mouse.0, self.mouse.1))
        else {
            return;
        };
        if h != actual {
            return;
        }
        let item = match h {
            Hit::Item(_, g, id) if id != BIN => array(&self.group(g)["items"])
                .iter()
                .find(|v| v["id"] == *id),
            Hit::Branch(_, _, Some(_)) => self.cascade.hovered_item(h),
            _ => None,
        };
        let Some(row) = item else { return };
        let folder = row["isDir"] == true;
        let flags = row["attributes"].as_u64().unwrap_or(0);
        // A browsing flyout owns this hover. Don't cover it with another card.
        if folder
            && (matches!(h, Hit::Branch(..))
                || (!h.window().is_empty()
                    && self.spec(h.window())["expandFolders"] != false
                    && flags & 0x441400 == 0))
        {
            return;
        }
        let path = strval(row, "path");
        let name = strval(row, "name");
        if name.is_empty() || path.is_empty() {
            return;
        }
        let size = row["size"].as_u64();
        let details =
            crate::native_picker::item_tip_fields(name, folder, size, row["modified"].as_i64());
        let wants_link = !folder
            && flags & 0x441400 == 0
            && !path.starts_with(r"\\")
            && size.is_some_and(|n| n <= 1024 * 1024)
            && files::shortcut::is_link(Path::new(path));
        self.item_tip = Some(Card {
            hit: h.clone(),
            source: *anchor,
            name: name.into(),
            path: path.into(),
            size,
            modified: row["modified"].as_i64(),
            folder,
            details,
            target: None,
            wants_link,
            ticket: None,
            painted: None,
        });
        self.request_target()
    }

    fn request_target(&mut self) {
        let Some(c) = &mut self.item_tip else { return };
        if !c.wants_link
            || self
                .waiting
                .values()
                .any(|r| matches!(r, Reply::ShortcutHint))
        {
            return;
        }
        c.wants_link = false;
        self.seq += 1;
        // Optional metadata can be skipped if the file queue is full.
        let job = json!({"op":"shortcutHint","path":c.path,"id_":self.seq});
        if self.tx.try_send(job).is_ok() {
            c.ticket = Some(self.seq);
            self.waiting.insert(self.seq, Reply::ShortcutHint);
        }
    }
    pub(super) fn accept_target(&mut self, id: u64, data: Value) {
        if let Some(c) = &mut self.item_tip
            && c.ticket == Some(id)
        {
            c.ticket = None;
            if let Value::String(target) = data {
                c.target = Some(target);
                c.painted = None;
                self.redraw = true;
            }
        }
        // A previous request can outlive the hovered tile, e.g. after a tab
        // change. Only the card currently on screen can accept that ticket.
        self.request_target();
    }

    pub(super) fn item_tip_layer(
        &mut self,
        hits: &[(Rect, Hit)],
        screen: Monitor,
    ) -> Option<Layer> {
        let c = self.item_tip.as_mut()?;
        let (x, y) = self.mouse;
        if !self.tips_enabled
            || self.dragging
            || self.foreign
            || self.pressed.is_some()
            || self.preview
            || self.hover.as_ref() != Some(&c.hit)
            || hits
                .iter()
                .rev()
                .find(|(r, _)| r.contains(x, y))
                .is_none_or(|(r, h)| *r != c.source || h != &c.hit)
        {
            self.item_tip = None;
            return None;
        }
        if c.painted.is_none() {
            c.painted = c.paint(screen, (x, y), hits)
        }
        c.painted.as_ref().map(|(_, layer)| layer.clone())
    }
}
impl Card {
    // Used only by the detached test host for its own private fixture.
    pub(super) fn probe(&self) -> Option<Value> {
        let (r, _) = self.painted.as_ref()?;
        Some(json!({"x":r.x,"y":r.y,"w":r.w,"h":r.h,"name":self.name,
            "rows":self.details,"target":self.target,"window":self.hit.window()}))
    }
    fn paint(&self, m: Monitor, point: (i32, i32), hits: &[(Rect, Hit)]) -> Option<(Rect, Layer)> {
        let pad = m.px(13);
        let width = m.px(372).min(m.area.w - 2 * m.px(6));
        let content = width - 2 * pad;
        if content < m.px(172) {
            return None;
        }
        let measure = Painter::new(1, 1)?;
        let title = wrap(&self.name, 10, |s| {
            measure.measure(s, m.px(13), true) <= content
        });
        let col = self
            .details
            .iter()
            .map(|(k, _)| *k)
            .chain([t("所在位置", "Location"), t("目标", "Target")])
            .map(|s| measure.measure(s, m.px(12), false))
            .max()
            .unwrap_or_default()
            .min(content / 3)
            + m.px(16);
        let fit = |s: &str| measure.measure(s, m.px(12), false) <= content - col;
        let parent = Path::new(&self.path)
            .parent()
            .and_then(Path::to_str)
            .unwrap_or_default();
        let mut rows = Vec::with_capacity(5);
        for (name, value) in &self.details {
            rows.push((*name, wrap(value, 1, fit), INK))
        }
        let split = rows.len();
        if let Some(v) = &self.target {
            rows.push((t("目标", "Target"), wrap(v, 4, fit), MINT))
        }
        if !parent.is_empty() {
            rows.push((t("所在位置", "Location"), wrap(parent, 3, fit), SUB))
        }
        let line = m.px(19);
        let gap = m.px(3);
        let heading = title.len() as i32 * m.px(20) + m.px(7);
        let height = pad * 2
            + heading
            + rows
                .iter()
                .map(|(_, v, _)| v.len() as i32 * line + gap)
                .sum::<i32>()
            - gap
            + if rows.len() > split { m.px(12) } else { 0 };
        let bounds = place(m, self.source, point, width, height, hits)?;
        let mut p = Painter::new(width, height)?;
        p.round(0, 0, width, height, m.px(9), 0xff000000 | DEEP);
        p.outline(0, 0, width, height, m.px(9), HAIRLINE);
        let mut y = pad;
        for part in title {
            p.text(pad, y, content, m.px(20), m.px(13), INK, &part, true, false);
            y += m.px(20);
        }
        y += m.px(7);
        for (i, (name, parts, color)) in rows.into_iter().enumerate() {
            if i == split {
                p.round(pad, y + m.px(4), content, 1, 0, HAIRLINE);
                y += m.px(12);
            }
            p.text(
                pad,
                y,
                col - m.px(6),
                line,
                m.px(12),
                SUB,
                name,
                false,
                false,
            );
            for part in parts {
                p.text(
                    pad + col,
                    y,
                    content - col,
                    line,
                    m.px(12),
                    color,
                    &part,
                    false,
                    false,
                );
                y += line;
            }
            y += gap;
        }
        Some((bounds, Layer::new(bounds.x, bounds.y, p.finish(), true)))
    }
}

pub(super) fn place(
    m: Monitor,
    item: Rect,
    mouse: (i32, i32),
    w: i32,
    h: i32,
    hits: &[(Rect, Hit)],
) -> Option<Rect> {
    let inset = m.px(6);
    let a = m.area;
    let safe = Rect {
        x: a.x + inset,
        y: a.y + inset,
        w: a.w - 2 * inset,
        h: a.h - 2 * inset,
    };
    if w > safe.w || h > safe.h {
        return None;
    }
    let gap = m.px(9);
    let (x, y) = mouse;
    let candidates = [
        (item.x + item.w + gap, item.y),
        (item.x - w - gap, item.y),
        (x + m.px(12), item.y + item.h + gap),
        (x + m.px(12), item.y - h - gap),
    ];
    let panels = candidates.map(|(x, y)| Rect { x, y, w, h }.clip(safe));
    // Prefer free space. A list row spanning the board can be avoided
    // vertically even on a monitor too narrow to fit a card alongside.
    panels
        .into_iter()
        .filter(|r| !r.contains(x, y))
        .min_by_key(|r| {
            let n = hits
                .iter()
                .filter(|(b, h)| {
                    matches!(h, Hit::Item(..) | Hit::Branch(_, _, Some(_))) && r.intersects(*b)
                })
                .count();
            (r.intersects(item), n)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_segmentation::UnicodeSegmentation;
    #[test]
    fn wraps_graphemes_and_paths_without_losing_file_extensions() {
        let sample = "项目 👩‍💻 记录 e\u{301} 年度计划书.xlsx";
        let rows = wrap(sample, 10, |s| s.graphemes(true).count() <= 5);
        assert_eq!(rows.concat(), sample);
        assert!(rows.iter().any(|s| s.contains("👩‍💻")));
        assert!(rows.iter().any(|s| s.contains("e\u{301}")));
        let text = r"C:\Folder\Two Words\file.txt";
        let rows = wrap(text, 3, |s| s.len() <= 15);
        assert_eq!(rows.concat(), text);
        assert_eq!(rows[0], r"C:\Folder\");
        let long = format!("D:\\{}\\应用.exe", "目录".repeat(1200));
        let rows = wrap(&long, 3, |s| s.chars().count() <= 26);
        assert_eq!(rows.len(), 3);
        assert!(rows[2].ends_with("应用.exe"));
        assert!(rows[2].contains('…'));
    }
    #[test]
    fn all_edges_of_secondary_displays_keep_the_pointer_free() {
        for scale in [1., 1.25, 1.5, 2.] {
            let screen = Monitor {
                area: Rect {
                    x: -1920,
                    y: -280,
                    w: 1920,
                    h: 1080,
                },
                scale,
            };
            for (x, y) in [(-1920, -280), (-110, -280), (-1920, 700), (-110, 700)] {
                let source = Rect {
                    x,
                    y,
                    w: 100,
                    h: 94,
                };
                let pointer = (x + 60, y + 64);
                let r =
                    place(screen, source, pointer, screen.px(372), screen.px(182), &[]).unwrap();
                assert_eq!(r, r.clip(screen.area));
                assert!(!r.contains(pointer.0, pointer.1) && !r.intersects(source));
            }
        }
        let screen = Monitor {
            area: Rect {
                x: 0,
                y: 0,
                w: 980,
                h: 600,
            },
            scale: 1.,
        };
        let item = Rect {
            x: 125,
            y: 58,
            w: 107,
            h: 101,
        };
        let neighbour = Rect { x: 248, ..item };
        let r = place(
            screen,
            item,
            (180, 95),
            360,
            175,
            &[(neighbour, Hit::Item("w".into(), "g".into(), "k".into()))],
        )
        .unwrap();
        assert!(!r.intersects(neighbour));
    }
    #[test]
    fn old_target_reply_cannot_overwrite_next_file_and_never_starts_two_lookups() {
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let mut s = Scene::new(tx, true, 0, None);
        let _initial = rx.try_recv().unwrap();
        s.data = json!({"groups":[{"id":"g","items":[
            {"id":"a","path":"C:\\one.lnk","name":"one.lnk","isDir":false,"size":87},
            {"id":"b","path":"C:\\two.lnk","name":"two.lnk","isDir":false,"size":95}
        ]}]});
        let arm = |s: &mut Scene, key: &str| {
            let h = Hit::Item("window".into(), "g".into(), key.into());
            s.hits = vec![(
                Rect {
                    x: 0,
                    y: 0,
                    w: 40,
                    h: 50,
                },
                h.clone(),
            )];
            s.mouse = (12, 20);
            s.hover = Some(h);
            s.begin_item_tip();
        };
        arm(&mut s, "a");
        let job = rx.try_recv().unwrap();
        assert_eq!(job["op"], "shortcutHint");
        s.cancel_item_tip();
        arm(&mut s, "b");
        assert!(rx.try_recv().is_err());
        s.receive(json!({"id":job["id_"],"data":"C:\\one.exe"}));
        assert!(s.item_tip.as_ref().unwrap().target.is_none());
        let second = rx.try_recv().unwrap();
        assert_eq!(second["path"], "C:\\two.lnk");
        s.receive(json!({"id":second["id_"],"data":"C:\\two.exe"}));
        assert_eq!(
            s.item_tip.as_ref().unwrap().target.as_deref(),
            Some("C:\\two.exe")
        );
        s.data["groups"][0]["items"][1]["size"] = 96.into();
        s.check_item_tip();
        assert!(s.item_tip.is_none());
    }
}
