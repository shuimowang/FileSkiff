use super::*;
use crate::native_picker::{
    keys::Scope,
    view::{field, hint_in},
};
use gpui_component::{input::Input, scroll::Scrollbar};

fn expand(
    s: &str,
    bounds: Range<usize>,
    hits: &[Range<usize>],
    cursor: usize,
) -> (String, Vec<(Range<usize>, bool)>) {
    let text = &s[bounds.clone()];
    let mut out = String::with_capacity(text.len());
    let mut styled = Vec::new();
    let first = hits.partition_point(|r| r.end <= bounds.start);
    let mut at = bounds.start;
    for (idx, hit) in hits.iter().enumerate().skip(first) {
        if hit.start >= bounds.end {
            break;
        }
        let a = hit.start.max(bounds.start);
        let b = hit.end.min(bounds.end);
        if a >= b {
            continue;
        }
        out.push_str(&s[at..a].replace('\t', "    "));
        let before = out.len();
        out.push_str(&s[a..b].replace('\t', "    "));
        styled.push((before..out.len(), idx == cursor));
        at = b;
    }
    out.push_str(&s[at..bounds.end].replace('\t', "    "));
    (out, styled)
}
impl Inspector {
    pub(in super::super) fn plain_locator(
        &self,
        doc: &Document,
        p: Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let n = doc.len_lines();
        if let Some(input) = self.jump.input.as_ref() {
            return div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(86.)).child(field(Input::new(input), p)))
                .child(format!("/ {n}"))
                .into_any_element();
        }
        let current = self.line_number() + 1;
        let label = t("跳转到行", "Go to line");
        div()
            .id("line-locator")
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .rounded_md()
            .px_2()
            .py_1()
            .cursor_pointer()
            .text_color(p.ink)
            .hover(move |d| d.bg(p.over).text_color(p.active))
            .child(crate::i18n::fmt!("第 {current} 行 / {n}","Line {current} / {n}";current,n))
            .tooltip(hint_in(Scope::Preview, label, "Ctrl+G"))
            .on_click(cx.listener(|s, _, w, cx| s.start_jump(w, cx)))
            .into_any_element()
    }

    pub(in super::super) fn plain_view(
        &self,
        doc: &Document,
        p: Palette,
        cx: &Context<Self>,
    ) -> Div {
        let state = self.full.as_ref().unwrap();
        let list = uniform_list(
            "plain-preview",
            state.plain.count(doc),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let Some(doc) = &s.page.text else {
                    return Vec::new();
                };
                let reader = s.full.as_ref().unwrap();
                let selection = &reader.plain;
                let rows = selection.rows(doc);
                range
                    .filter_map(|i| {
                        let bytes = doc.slice(rows, i)?;
                        let logical = index_at(&doc.lines, bytes.start);
                        let starts_here = doc.lines[logical] as usize == bytes.start;
                        let selected = selection
                            .anchor
                            .zip(selection.lead)
                            .is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&logical));
                        let (visible, hits) = expand(doc, bytes, &selection.hits, reader.current);
                        let active = hits.iter().any(|v| v.1);
                        let text = StyledText::new(visible).with_highlights(hits.into_iter().map(
                            |(bytes, current)| {
                                (
                                    bytes,
                                    HighlightStyle {
                                        color: Some(if current { p.active } else { p.ink }),
                                        background_color: Some(if current {
                                            p.selected
                                        } else {
                                            p.soft
                                        }),
                                        font_weight: Some(FontWeight::BOLD),
                                        ..Default::default()
                                    },
                                )
                            },
                        ));
                        Some(
                            div()
                                .id(("visible-text-row", i))
                                .h(px(ROW_HEIGHT))
                                .w_full()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .font_family("Consolas")
                                .when(active || selected, |d| {
                                    d.bg(if selected { p.selected } else { p.soft })
                                })
                                .when(!active && !selected, |d| d.hover(move |d| d.bg(p.over)))
                                .child(
                                    div()
                                        .w(px(66.))
                                        .h_full()
                                        .flex_none()
                                        .flex()
                                        .justify_end()
                                        .items_center()
                                        .text_color(if selected || active {
                                            p.active
                                        } else {
                                            p.dim
                                        })
                                        .text_size(px(12.))
                                        .border_r_1()
                                        .border_color(p.divider)
                                        .pr_3()
                                        .mr_3()
                                        .child(if starts_here {
                                            (logical + 1).to_string()
                                        } else {
                                            "↳".to_string()
                                        }),
                                )
                                .child(div().flex_none().whitespace_nowrap().child(text))
                                .on_click(cx.listener(move |s, ev: &ClickEvent, w, cx| {
                                    if let Some(reader) = &mut s.full {
                                        if let Some(handle) = reader.restore.clone() {
                                            handle.focus(w, cx);
                                        }
                                        reader.plain.extend(logical, ev.modifiers().shift);
                                        s.copied = false;
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&state.lines)
        .size_full();
        div()
            .relative()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .w_full()
            .bg(p.bg)
            .py_2()
            .child(list)
            .child(Scrollbar::vertical(&state.lines).viewport_from_layout())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hit_positions_account_for_tabs_and_wrapped_matches() {
        let s = "行\t笔记 🧭";
        let hit = 3..10;
        let matches = std::slice::from_ref(&hit);
        let (row, styles) = super::expand(s, 0..7, matches, 0);
        assert_eq!(&row[styles[0].0.clone()], "    笔");
        let (row, styles) = super::expand(s, 7..s.len(), matches, 0);
        assert_eq!(&row[styles[0].0.clone()], "记");
    }
}
