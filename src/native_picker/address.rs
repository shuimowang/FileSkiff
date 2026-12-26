//! Breadcrumbs are derived from the path already in memory. No directory
//! enumeration or path resolution runs from GPUI's render callback.
pub(super) mod resolve;
use super::{
    Browser,
    view::{Palette, glyph, icon_button},
};
use crate::i18n::t;
use gpui::{prelude::*, *};
use gpui_component::input::Input;
use std::path::Path;

const GAP: f32 = 13.;
const MORE: f32 = 25.;

struct Part<'a> {
    label: &'a str,
    path: &'a Path,
    width: f32,
}

fn parts(path: &Path, measure: impl Fn(&str) -> f32) -> Vec<Part<'_>> {
    let mut result = Vec::new();
    for dir in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let label = dir
            .file_name()
            .unwrap_or_else(|| dir.as_os_str())
            .to_str()
            .unwrap_or_default();
        // Keep the ancestor as a Path so UNC, extended and drive roots stay
        // valid navigation targets, independent of the displayed caption.
        result.push(Part {
            label,
            path: dir,
            width: measure(label) + 12.,
        });
    }
    result.reverse();
    result
}

#[derive(Debug)]
struct Slot {
    index: usize,
    width: f32,
    omitted: bool,
}

// Preserve the current folder first. If the entire path doesn't fit,
// collapse the *middle*, showing as many of the closest ancestors as fit.
fn arrange(parts: &[Part<'_>], room: f32) -> Vec<Slot> {
    if parts.is_empty() {
        return vec![];
    }
    let last = parts.len() - 1;
    let room = room.max(0.);
    let slot = |index, width| Slot {
        index,
        width,
        omitted: false,
    };
    let total = parts.iter().map(|p| p.width).sum::<f32>() + GAP * last as f32;
    if total <= room {
        return parts
            .iter()
            .enumerate()
            .map(|(i, p)| slot(i, p.width))
            .collect();
    }
    if last == 0 || room < 110. {
        return vec![slot(last, parts[last].width.min(room))];
    }
    let first = parts[0].width.min((room * 0.24).max(32.));
    let mut slots = vec![slot(0, first)];
    let free = room - first - GAP;
    if last == 1 {
        slots.push(slot(last, free.min(parts[last].width)));
        return slots;
    }
    let mut available = free - MORE - GAP;
    let end = parts[last].width.min(available);
    available -= end;
    let mut start = last;
    while start > 2 && parts[start - 1].width + GAP <= available {
        start -= 1;
        available -= parts[start].width + GAP;
    }
    // The ellipsis opens the closest collapsed ancestor, whose complete
    // path is also shown in its tooltip.
    slots.push(Slot {
        index: start - 1,
        width: MORE,
        omitted: true,
    });
    for (i, p) in parts.iter().enumerate().take(last).skip(start) {
        slots.push(slot(i, p.width));
    }
    slots.push(slot(last, end));
    slots
}

impl Browser {
    pub(super) fn address_field(&self, p: Palette) -> Input {
        super::view::field(Input::new(&self.location), p)
            .when(self.address.notice.is_some(), |v| v.border_color(p.danger))
    }

    pub(super) fn with_feedback(&self, p: Palette, content: Div, cx: &Context<Self>) -> Div {
        let warning = self.address.notice.as_deref();
        let message = warning.or_else(|| {
            self.address
                .waiting
                .then(|| t("正在检查路径…", "Checking path…"))
        });
        let tone = if warning.is_some() {
            p.danger
        } else {
            p.active
        };
        content.relative().when_some(message, |d, line| {
            let text = line.to_owned();
            let note = div()
                .id("address-feedback")
                .occlude()
                .flex()
                .gap_2()
                .items_center()
                .rounded_md()
                .border_1()
                .border_color(p.edge)
                .shadow_md()
                .bg(p.panel)
                .px_3()
                .py_2()
                .max_w_full()
                .text_color(p.ink)
                .text_size(px(12.))
                .line_height(px(18.))
                .child(
                    glyph(if warning.is_some() {
                        "\u{e7ba}"
                    } else {
                        "\u{e823}"
                    })
                    .text_color(tone),
                )
                .child(div().flex_1().min_w_0().child(text))
                .when(!self.address.editing(), |d| {
                    d.child(
                        icon_button("cancel-navigation", "\u{e711}", p)
                            .tooltip(super::view::fixed_hint(t("取消", "Cancel"), "Esc"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.address.clear();
                                cx.stop_propagation();
                                cx.notify();
                            })),
                    )
                });

            d.child(
                div()
                    .absolute()
                    .top(px(35.))
                    .left_0()
                    .right_0()
                    .child(deferred(note).with_priority(2)),
            )
        })
    }

    pub(super) fn breadcrumbs(&self, p: Palette, w: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.location.read(cx).focus_handle(cx).is_focused(w) {
            return self.address_field(p).into_any_element();
        }
        let width = self.address_width.max(0.);
        let folder = width >= 125.;
        let copy = width >= 92.;
        let trail = parts(Path::new(&self.session.path), |label| {
            let text: SharedString = label.replace(['\r', '\n'], " ").into();
            let run = w.text_style().to_run(text.len());
            let line = w.text_system().shape_line(text, px(13.), &[run], None);
            f32::from(line.width).ceil()
        });
        // Reserve a clickable stretch of whitespace for editing the path.
        let room = width - 24. - if folder { 24. } else { 0. } - if copy { 30. } else { 0. };
        let mut group = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .overflow_hidden();
        for (n, slot) in arrange(&trail, room).into_iter().enumerate() {
            let part = &trail[slot.index];
            let last = slot.index + 1 == trail.len();
            let path = part.path.to_string_lossy().into_owned();
            let title = path.clone();
            let label = if slot.omitted {
                "…".to_owned()
            } else {
                part.label.replace(['\r', '\n'], " ")
            };
            if n > 0 {
                group = group.child(
                    glyph("\u{e76c}")
                        .text_size(px(9.))
                        .text_color(p.dim)
                        .flex_none()
                        .w(px(GAP))
                        .text_center(),
                );
            }
            group = group.child(
                div()
                    .id(("crumb", slot.index))
                    .map(|row| self.place_controls(row, path.clone(), cx))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(slot.width))
                    .h(px(26.))
                    .flex_shrink_0()
                    .rounded_sm()
                    .px(px(4.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.soft).text_color(p.active))
                    .text_color(if last { p.ink } else { p.dim })
                    .when(last, |d| d.font_weight(FontWeight::MEDIUM))
                    .tooltip(super::view::hint(title, if last { "Ctrl+L" } else { "" }))
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        if last {
                            s.focus_input(&s.location, w, cx);
                        } else {
                            s.go(path.clone(), w, cx);
                        }
                    })),
            );
        }
        let mut bar = div()
            .id("address")
            .flex()
            .items_center()
            .min_w_0()
            .w_full()
            .h(px(super::appearance::CONTROL))
            .line_height(px(20.))
            .px(px(4.))
            .bg(p.field)
            .text_color(p.ink)
            .text_size(px(13.))
            .border_1()
            .border_color(p.edge)
            .rounded_md()
            .cursor_text()
            .overflow_hidden()
            .hover(move |d| d.border_color(p.dim))
            .on_click(cx.listener(|s, _, w, cx| s.focus_input(&s.location, w, cx)));
        if folder {
            bar = bar.child(
                div()
                    .id("address-edit")
                    .w(px(24.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_color(p.dim)
                    .cursor_pointer()
                    .child(glyph("\u{e8b7}"))
                    .tooltip(super::view::hint(
                        t("编辑地址", "Edit address"),
                        "Ctrl+L · Alt+D · F4",
                    )),
            );
        }
        bar = bar.child(group);
        if copy {
            bar = bar.child(
                icon_button("copy-address", "\u{e8c8}", p)
                    .h(px(26.))
                    .w(px(28.))
                    .text_color(p.dim)
                    .tooltip(super::view::hint(
                        t("复制当前目录路径", "Copy current folder path"),
                        if self.selected.is_empty() && self.source.is_empty() {
                            "Ctrl+Shift+C"
                        } else {
                            ""
                        },
                    ))
                    .on_click(cx.listener(|s, _, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(s.session.path.clone()));
                    })),
            );
        }
        bar.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{GAP, arrange, parts};
    use std::path::Path;
    #[test]
    fn navigation_targets_preserve_windows_roots() {
        let root = parts(Path::new(r"C:\"), |_| 25.);
        assert_eq!(root.len(), 1);
        assert_eq!(root[0].path, Path::new(r"C:\"));
        let unc = parts(Path::new(r"\\server\share\项目目录\test 2"), |_| 20.);
        assert_eq!(unc[0].path, Path::new(r"\\server\share\"));
        assert_eq!(unc[1].path, Path::new(r"\\server\share\项目目录"));
        assert_eq!(unc[2].label, "test 2");
    }

    #[test]
    fn constrained_trails_keep_last_directory_and_fit() {
        let dirs = parts(Path::new(r"C:\example\assets\very long path\目录"), |s| {
            s.chars().count() as f32 * 8.
        });
        for width in [0., 38., 109., 110., 180., 260., 820.] {
            let slots = arrange(&dirs, width);
            let actual =
                slots.iter().map(|p| p.width).sum::<f32>() + GAP * (slots.len() - 1) as f32;
            assert!(actual <= width + 0.01);
            assert_eq!(slots.last().unwrap().index, dirs.len() - 1);
            assert!(slots.windows(2).all(|w| w[0].index < w[1].index));
        }
        assert!(arrange(&dirs, 180.).iter().any(|slot| slot.omitted));
        assert_eq!(arrange(&dirs, 820.).len(), dirs.len());
    }
}
