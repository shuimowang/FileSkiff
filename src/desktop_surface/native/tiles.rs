//! Desktop tiles contain only their own art. The wallpaper stays live
//! through transparent pixels, including the margins around labels.
use super::Rect;
use crate::desktop_canvas::native::{Bitmap, Painter};
use serde_json::Value;

fn caption<'a>(title: &'a str, fits: impl Fn(&str) -> bool) -> (&'a str, &'a str) {
    let mut split = 0;
    for (pos, ch) in title.char_indices() {
        let end = pos + ch.len_utf8();
        if !fits(&title[..end]) {
            break;
        }
        split = end;
    }
    if split == 0 || split == title.len() {
        return (title, "");
    }
    if let Some(dot) = title[..split].rfind('.')
        && dot > 0
        && fits(&title[dot..])
    {
        split = dot;
    } else if title[split..].chars().count() == 1
        && let Some((pos, _)) = title[..split].char_indices().next_back()
        && pos > 0
        && fits(&title[pos..])
    {
        split = pos;
    }
    let (first, second) = title.split_at(split);
    (first.trim_end(), second.trim_start())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn tile(
    item: &Value,
    area: Rect,
    scale: f32,
    edge: i32,
    image: Option<&Bitmap>,
    hot: bool,
    selected: bool,
    target: bool,
) -> Option<Bitmap> {
    if !scale.is_finite() || !(0.25..=8.).contains(&scale) {
        return None;
    }
    let (w, h) = (area.w, area.h);
    let mut p = Painter::new(w, h)?;
    let px = |n: f32| (n * scale).round() as i32;
    let r = px(4.);
    let bin = item["id"] == "recycle-bin";
    let folder = item["isDir"] == true;
    if selected || hot {
        let fill = match (selected, hot) {
            (true, true) => 0x6677baff,
            (true, false) => 0x4f78bcff,
            _ => 0x29e6f1ff,
        };
        p.round(0, 0, w, h, r, fill);
        p.outline(
            0,
            0,
            w,
            h,
            r,
            if selected { 0x99b2ddff } else { 0x47ffffff },
        );
    }
    if target {
        let tint = if bin { 0xffffb5a9 } else { 0xff92f6dc };
        for d in 0..px(2.).max(2) {
            p.outline(d, d, w - d * 2, h - d * 2, r.saturating_sub(d), tint)
        }
    }
    let edge = edge.clamp(1, w.min(h));
    let top = px(2.);
    if let Some(bmp) = image {
        p.image((w - edge) / 2, top, edge, bmp);
    } else {
        let (text, color) = if bin {
            ("\u{e74d}", 0xffd4edff)
        } else if folder {
            ("\u{e8b7}", 0xffffd461)
        } else {
            ("\u{e7c3}", 0xffeef6ff)
        };
        p.symbol(0, top, w, edge, (edge * 82 / 100).max(1), color, text);
    }
    let name = item["title"].as_str().unwrap_or_default();
    let pad = px(3.);
    let width = w - 2 * pad;
    let start = top + edge + px(1.);
    let advance = px(15.).min((h - start - 1) / 2);
    let size = px(12.).min(advance - 1);
    if size > 0 && width > 0 {
        let (a, b) = caption(name, |part| p.measure(part, size, false) <= width);
        for (y, text) in [(start, a), (start + advance, b)] {
            if text.is_empty() {
                continue;
            }
            let delta = px(1.).max(1);
            // Darken the baseline and sides for legibility on light wallpaper.
            for (dx, dy, alpha) in [
                (0, delta, 0xeb000000),
                (-delta, 0, 0x99000000),
                (delta, 0, 0x99000000),
                (0, -1, 0x78000000),
            ] {
                p.text(
                    pad + dx,
                    y + dy,
                    width,
                    advance,
                    size,
                    alpha,
                    text,
                    false,
                    true,
                );
            }
            p.text(pad, y, width, advance, size, 0xffffffff, text, false, true);
        }
    }
    Some(p.finish())
}

#[cfg(test)]
mod tests {
    use super::caption;
    #[test]
    fn wrapping_keeps_extension_and_unicode_boundaries() {
        let fits = |part: &str| part.chars().count() <= 6;
        assert_eq!(caption("计划书.txt", fits), ("计划书", ".txt"));
        assert_eq!(caption("桌面-😊", fits), ("桌面-😊", ""));
        assert_eq!(caption("ABCDE😊文", fits), ("ABCDE", "😊文"));
    }
}
