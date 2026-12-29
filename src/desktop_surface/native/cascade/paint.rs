use super::super::board::{DEEP, HAIRLINE, HOVER, INK, MINT, SELECT, SUB};
use super::*;

impl Scene {
    pub(in super::super) fn paint_folders(
        &mut self,
        layers: &mut Vec<Layer>,
        hits: &mut Vec<(Rect, Hit)>,
    ) -> Result<()> {
        // A watcher may update a different tab while a menu is open.
        // Keep it iff the same source folder still occupies the same cell.
        if let Some(first) = self.cascade.levels.first()
            && (self.spec(first.anchor.window())["expandFolders"] == false
                || !hits
                    .iter()
                    .any(|(r, h)| h == &first.anchor && *r == first.origin)
                || self.item(first.anchor.key())["isDir"] != true)
        {
            self.reset_folders();
            return Ok(());
        }
        for level in &self.cascade.levels {
            let r = level.area;
            let px = |v| level.monitor.px(v);
            let mut p = Painter::new(r.w, r.h).ok_or_else(msg_error)?;
            let left = px(12);
            let title = px(38);
            p.round(0, 0, r.w, r.h, px(11), 0xf9000000 | DEEP);
            p.outline(0, 0, r.w, r.h, px(11), HAIRLINE);
            p.round(left, title - 1, r.w - left * 2, 1, 0, HAIRLINE);
            hits.push((r, level.hit(None)));
            p.symbol(left, 0, px(17), title, px(15), MINT, "\u{e838}");
            p.text(
                left + px(24),
                0,
                r.w - px(88),
                title,
                px(13),
                INK,
                &level.label,
                true,
                false,
            );
            if !level.items.is_empty() {
                let count = format!("{}{}", level.items.len(), if level.more { "+" } else { "" });
                p.text(
                    r.w - px(57),
                    0,
                    px(50),
                    title,
                    px(11),
                    SUB,
                    &count,
                    false,
                    true,
                );
            } else {
                p.text(
                    left,
                    title,
                    r.w - left * 2,
                    px(32),
                    px(12),
                    SUB,
                    &level.hint,
                    false,
                    true,
                );
            }
            for (index, row) in level
                .items
                .iter()
                .enumerate()
                .skip(level.scroll)
                .take(level.visible())
            {
                let Some(whole) = level.row(index) else {
                    continue;
                };
                let hit = level.hit(Some(index));
                let chosen = Some(&hit) == self.drop.as_ref()
                    || Some(&hit) == self.cascade.cursor.as_ref()
                    || self.cascade.levels.iter().any(|v| v.anchor == hit);
                let y = whole.y - r.y;
                if chosen || self.hover.as_ref() == Some(&hit) {
                    p.round(
                        px(5),
                        y + 1,
                        r.w - px(10),
                        whole.h - 2,
                        px(6),
                        if chosen { SELECT } else { HOVER },
                    );
                }
                let dir = row["isDir"] == true;
                let y0 = y + (whole.h - px(17)) / 2;
                if let Some(icon) = self.icons.images.get(strval(row, "path")) {
                    p.image(left, y0, px(17), icon);
                } else {
                    p.symbol(
                        left,
                        y,
                        px(17),
                        whole.h,
                        px(15),
                        if dir { MINT } else { SUB },
                        if dir { "\u{e8b7}" } else { "\u{e8a5}" },
                    );
                }
                p.text(
                    left + px(24),
                    y,
                    r.w - px(70),
                    whole.h,
                    px(13),
                    INK,
                    strval(row, "title"),
                    false,
                    false,
                );
                if dir {
                    p.symbol(r.w - px(30), y, px(18), whole.h, px(10), SUB, "\u{e76c}");
                }
                hits.push((whole, hit));
            }
            if level.items.len() > level.visible() {
                let height = r.h - title - px(6);
                let thumb =
                    (height * level.visible() as i32 / level.items.len() as i32).max(px(16));
                let top = (height - thumb) * level.scroll as i32
                    / (level.items.len() - level.visible()) as i32;
                p.round(r.w - px(5), title + top, px(2), thumb, px(1), SUB);
            }
            layers.push(Layer::new(r.x, r.y, p.finish(), true));
        }
        Ok(())
    }
}
