//! Shared read-only list geometry for the shelf and folder activity.
use super::super::widgets;
use super::*;
use std::path::Path;

struct Rows {
    area: Rect,
    step: i32,
    max: i32,
}
impl Rows {
    fn new(spec: &Value, d: Dpi, bounds: Rect, n: usize) -> Self {
        let step = d.px(50);
        let pane = content_bounds(spec, d, bounds);
        let header = d.px(40)
            + if spec["kind"] == "activity" {
                d.px(28)
            } else {
                0
            };
        let area = rect(
            d.px(7),
            header + d.px(4),
            pane.w - d.px(19),
            (pane.h - header - d.px(12)).max(0),
        );
        Self {
            area,
            step,
            max: (step * n as i32 - area.h).max(0),
        }
    }
    fn cell(&self, n: usize) -> Rect {
        rect(
            self.area.x,
            n as i32 * self.step,
            self.area.w,
            self.step - 2,
        )
    }
}

pub(in crate::desktop_surface::native) fn collection_order<'a>(
    rows: &'a [Value],
    spec: &Value,
    bounds: Rect,
    scale: f32,
) -> Order<'a> {
    let layout = Rows::new(spec, Dpi(scale), bounds, rows.len());
    let group = if spec["kind"] == "shelf" {
        "shelf"
    } else {
        "activity"
    };
    let items = rows
        .iter()
        .enumerate()
        .map(|(i, item)| Entry {
            item,
            group,
            rect: layout.cell(i),
        })
        .collect();
    Order {
        items,
        viewport: layout.area.h,
        limit: layout.max,
    }
}

impl Board<'_> {
    fn list_header(&mut self, spec: &Value, n: usize) {
        let d = self.d;
        let w = self.bounds.w;
        let height = d.px(40);
        let side = d.px(27);
        let shelf = spec["kind"] == "shelf";
        let mut x = w - d.px(7);
        for (key, icon, accent) in [
            ("close", "\u{e711}", false),
            ("more", "\u{e712}", false),
            if shelf {
                ("shelf-paste", "\u{e77f}", false)
            } else {
                ("activity-folder", "\u{e8b7}", false)
            },
            (
                "fold",
                if spec["autoFold"] == true {
                    "\u{e718}"
                } else {
                    "\u{e70e}"
                },
                spec["autoFold"] == true,
            ),
        ] {
            if spec["temporary"] == true && key != "close" {
                continue;
            }
            x -= side;
            self.tool(
                rect(x, (height - side) / 2, side, side),
                key,
                icon,
                if key == "close" { 12 } else { 14 },
                accent,
            );
            x -= d.px(2);
        }
        let left = d.px(13);
        self.glyph(
            rect(left, 0, d.px(18), height),
            16,
            if shelf { 0xffffce72 } else { MINT },
            if shelf { "\u{e7b8}" } else { "\u{e9d9}" },
        );
        let label = text(spec, "title").trim();
        let title = if label.is_empty() {
            widgets::label(text(spec, "kind"))
        } else {
            label
        };
        let start = d.px(38);
        let count = n.to_string();
        let count_width = self.p.measure(&count, d.px(11), true) + d.px(14);
        let width = self
            .p
            .measure(title, d.px(14), true)
            .min(x - start - count_width - d.px(10))
            .max(0);
        self.label(
            rect(start, 0, width + d.px(2), height),
            14,
            INK,
            title,
            true,
            false,
        );
        let badge = rect(
            start + width + d.px(7),
            (height - d.px(18)) / 2,
            count_width,
            d.px(18),
        );
        self.box_fill(badge, 8, 0x2474dfc8);
        self.label(badge, 11, MINT, &count, true, true);
    }
    fn file_line(
        &mut self,
        r: Rect,
        row: &Value,
        spec: &Value,
        selected: &HashSet<String>,
        icons: &HashMap<String, Bitmap>,
    ) {
        let shelf = spec["kind"] == "shelf";
        let d = self.d;
        let key = text(row, "id");
        let hit = Hit::Item(
            self.id.to_owned(),
            if shelf { "shelf" } else { "activity" }.into(),
            key.into(),
        );
        let live = widgets::usable(row);
        if selected.contains(key) {
            self.box_fill(r, 7, SELECT);
            self.edge(r, 7, SEL_EDGE);
        } else if self.hover == Some(&hit) {
            self.box_fill(r, 7, HOVER);
        }
        let edge = d.px(25);
        let icon = rect(r.x + d.px(8), r.y + (r.h - edge) / 2, edge, edge);
        let path = text(row, "path");
        if live {
            self.visible.push(path.to_owned());
        }
        if let Some(image) = icons.get(path).filter(|_| live) {
            self.p.image(icon.x, icon.y, edge, image);
            self.resolved += 1;
        } else if !live {
            self.glyph(icon, 17, 0xffe2a697, "\u{e7ba}");
        } else if row["isDir"] == true {
            self.glyph(icon, 19, 0xffffce57, "\u{e8b7}");
        } else {
            self.glyph(icon, 18, SUB, "\u{e8a5}");
        }
        let start = icon.x + edge + d.px(9);
        let end = r.x + r.w - d.px(8);
        let w = end - start;
        let tone = match text(row, "code") {
            "Deleted" => 0xffffad9e,
            "Created" | "Downloaded" => MINT,
            "Renamed" => 0xffffd07b,
            "Changed" => 0xffa6caff,
            _ => SUB,
        };
        let meta = if !shelf {
            text(row, "event").to_owned()
        } else if !live {
            t("已失效", "Unavailable").into()
        } else if row["isDir"] == true {
            t("文件夹", "Folder").into()
        } else {
            row["size"]
                .as_u64()
                .map(crate::native_picker::format_file_bytes)
                .unwrap_or_default()
        };
        let top = r.y + d.px(4);
        let block = self.p.measure(&meta, d.px(11), false).min(w / 3) + d.px(2);
        self.label(
            rect(start, top, w - block - d.px(7), d.px(21)),
            13,
            if live { INK } else { SUB },
            text(row, "name"),
            false,
            false,
        );
        self.label(
            rect(end - block, top, block, d.px(21)),
            11,
            tone,
            &meta,
            false,
            false,
        );
        let suffix = text(row, "when");
        let at = if suffix.is_empty() {
            end
        } else {
            let width = self.p.measure(suffix, d.px(11), false) + d.px(2);
            self.label(
                rect(end - width, top + d.px(20), width, d.px(18)),
                11,
                SUB,
                suffix,
                false,
                false,
            );
            end - width - d.px(9)
        };
        let parent = Path::new(path)
            .parent()
            .and_then(Path::to_str)
            .unwrap_or_default();
        let detail = if !live && !text(row, "issue").is_empty() {
            text(row, "issue").to_string()
        } else if !shelf && row["code"] == "Renamed" && !text(row, "oldPath").is_empty() {
            let old = Path::new(text(row, "oldPath"))
                .file_name()
                .and_then(|v| v.to_str())
                .unwrap_or_default();
            format!("{old}  →  {}", text(row, "name"))
        } else if !shelf && !text(spec, "path").is_empty() && spec["recursive"] != true {
            if row["isDir"] == true {
                t("文件夹", "Folder").to_owned()
            } else {
                let ext = Path::new(path)
                    .extension()
                    .and_then(|v| v.to_str())
                    .filter(|ext| ext.len() < 12)
                    .unwrap_or("")
                    .to_uppercase();
                let size = row["size"]
                    .as_u64()
                    .map(crate::native_picker::format_file_bytes)
                    .unwrap_or_default();
                [ext, size]
                    .into_iter()
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
                    .join("  ·  ")
            }
        } else {
            location(parent, |s| self.p.measure(s, d.px(11), false) <= at - start)
        };
        self.label(
            rect(start, top + d.px(20), at - start, d.px(18)),
            11,
            SUB,
            &detail,
            false,
            false,
        );
        self.mark(r, hit);
    }
}

#[allow(clippy::too_many_arguments)]
pub(in crate::desktop_surface::native) fn render_collection(
    spec: &Value,
    rows: &[Value],
    status: &str,
    bounds: Rect,
    scale: f32,
    scroll: i32,
    selected: &HashSet<String>,
    hover: Option<&Hit>,
    drop: Option<&Hit>,
    icons: &HashMap<String, Bitmap>,
    activity: &super::super::activity::Activity,
) -> Option<Output> {
    let d = Dpi(scale.clamp(0.5, 8.));
    let mut b = Board {
        activity,
        p: Painter::new(bounds.w, bounds.h)?,
        id: spec["id"].as_str()?,
        bounds,
        d,
        clip: rect(0, 0, bounds.w, bounds.h),
        hover,
        drop,
        hits: vec![],
        visible: vec![],
        resolved: 0,
    };
    let shelf = spec["kind"] == "shelf";
    let bar = header_height(scale);
    let folded = bounds.h <= bar;
    let layout = Rows::new(spec, d, bounds, rows.len());
    let area = layout.area;
    b.shell(spec, bar, if !shelf && !folded { d.px(28) } else { 0 });
    b.list_header(spec, rows.len());
    if !folded {
        if !shelf {
            let path = text(spec, "path");
            let badge = text(spec, "stateLabel");
            let badge_w = if badge.is_empty() {
                0
            } else {
                (b.p.measure(badge, d.px(11), false) + d.px(6)).min(bounds.w / 3)
            };
            let source = rect(d.px(12), bar, bounds.w - d.px(24) - badge_w, d.px(28));
            let button = Hit::Tool(b.id.to_owned(), "rule-source");
            let interactive = spec["temporary"] != true;
            if interactive {
                if hover == Some(&button) {
                    b.box_fill(source, 5, HOVER);
                }
                b.mark(source, button);
            }
            let room = (source.w - d.px(22)).max(1);
            let label = if path.is_empty() {
                let all = t("全部监控规则", "All monitor rules");
                let only = text(spec, "onlyFolder");
                let short = location(only, |s| {
                    b.p.measure(&format!("{all} · {s}"), d.px(12), false) < room
                });
                if only.is_empty()
                    || short.is_empty()
                    || b.p.measure(&format!("{all} · {short}"), d.px(12), false) > room
                {
                    all.to_owned()
                } else {
                    format!("{all} · {short}")
                }
            } else {
                location(path, |s| b.p.measure(s, d.px(12), false) < room)
            };
            b.label(
                rect(d.px(15), bar, room, d.px(28)),
                12,
                SUB,
                &label,
                false,
                false,
            );
            if interactive {
                let x = d.px(17) + b.p.measure(&label, d.px(12), false).min(room);
                b.glyph(rect(x, bar, d.px(14), d.px(28)), 10, SUB, "\u{e70d}");
            }
            if !badge.is_empty() {
                let slot = rect(source.x + source.w, bar, badge_w, d.px(28));
                b.label(
                    slot,
                    11,
                    if status.is_empty() || status == t("暂无变化记录", "No activity yet.") {
                        MINT
                    } else {
                        0xffffce72
                    },
                    badge,
                    false,
                    true,
                );
                if interactive {
                    b.mark(slot, Hit::Tool(b.id.into(), "monitor"));
                }
            }
        }
        let scroll = scroll.clamp(0, layout.max);
        b.clip(area);
        if rows.is_empty() {
            let mid = area.y + area.h / 2;
            if area.h > d.px(105) {
                b.glyph(
                    rect(area.x, mid - d.px(52), area.w, d.px(41)),
                    28,
                    if shelf { 0xffffce72 } else { MINT },
                    if shelf { "\u{e7b8}" } else { "\u{e9d9}" },
                );
            }
            let title = if shelf {
                t("拖入文件或文件夹", "Drop files or folders here")
            } else {
                status
            };
            let y = if area.h > d.px(105) {
                mid - d.px(5)
            } else {
                mid - d.px(24)
            };
            b.label(
                rect(area.x, y, area.w, d.px(23)),
                13,
                INK,
                title,
                false,
                true,
            );
            let hint = if shelf {
                t(
                    "仅添加引用，原文件保留在原处",
                    "Only references are added. Originals stay in place.",
                )
            } else if spec["temporary"] != true {
                b.mark(
                    rect(area.x, y + d.px(24), area.w, d.px(26)),
                    Hit::Tool(b.id.into(), "activity-folder"),
                );
                t("选择文件夹…", "Choose folder…")
            } else {
                ""
            };
            b.label(
                rect(area.x, y + d.px(24), area.w, d.px(24)),
                12,
                if shelf { SUB } else { MINT },
                hint,
                false,
                true,
            );
        } else {
            for (i, row) in rows
                .iter()
                .enumerate()
                .skip((scroll / layout.step) as usize)
            {
                let mut r = layout.cell(i);
                r.y += area.y - scroll;
                if r.y >= area.y + area.h {
                    break;
                }
                b.file_line(r, row, spec, selected, icons);
            }
        }
        b.unclip();
        b.scrollbar(area, scroll, layout.max);
        if spec["temporary"] == true {
            b.visit_footer(spec, selected.len());
        } else if spec["windowLocked"] != true {
            b.resize();
        }
    }
    Some(Output {
        bitmap: b.p.finish(),
        hits: b.hits,
        visible: b.visible,
        resolved: b.resolved,
        max_scroll: layout.max,
    })
}
