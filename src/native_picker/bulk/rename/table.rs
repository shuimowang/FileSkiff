//! Shared column geometry, virtualized variable-height preview and row actions.
use super::*;
use gpui_component::scroll::Scrollbar;

impl Browser {
    fn rename_table_head(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let b = &self.bulk;
        let filter = b.can_review() && !b.review.conflicts.is_empty();
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .h_8()
            .px_2()
            .border_b_1()
            .border_color(p.divider)
            .bg(p.chrome)
            .text_color(p.dim)
            .child(row_number("#".to_owned()))
            .child(div().flex_1().min_w_0().child(t("原名称", "Original name")))
            .child(arrow_slot())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(t("新名称", "New name")),
                    )
                    .when(!b.review.conflicts.is_empty(), |d| {
                        d.child(
                            toggle(
                                "filter-issues",
                                t("只看冲突", "Conflicts only"),
                                b.review.only_conflicts,
                                p,
                                filter,
                            )
                            .when(filter, |d| {
                                d.on_click(cx.listener(|s, _, _, cx| {
                                    if let Some(report) = &s.bulk.preview {
                                        let review = &mut s.bulk.review;
                                        review.only_conflicts = !review.only_conflicts;
                                        review.refresh(report);
                                        if review.only_conflicts
                                            && review.cursor.is_none()
                                            && let Some(first) = review.source(0)
                                        {
                                            review.select(first);
                                        }
                                        cx.notify();
                                    }
                                }))
                            }),
                        )
                    })
                    .child(
                        toggle(
                            "wrap-names",
                            t("自动换行", "Wrap names"),
                            b.review.wrap,
                            p,
                            !b.running,
                        )
                        .when(!b.running, |d| {
                            d.on_click(cx.listener(|s, _, _, cx| {
                                let review = &mut s.bulk.review;
                                review.wrap = !review.wrap;
                                review.scroll.remeasure();
                                if let Some(i) = review.cursor {
                                    review.select(i);
                                }
                                cx.notify();
                            }))
                        }),
                    ),
            )
            .child(edit_slot())
    }
}

// The header and variable-height rows reserve identical columns. Filenames
// take all remaining space and break at grapheme boundaries, even without spaces.
fn row_number(label: String) -> Div {
    div()
        .w(px(40.))
        .flex_shrink_0()
        .pr_3()
        .text_right()
        .text_size(px(META))
        .child(label)
}
fn arrow_slot() -> Div {
    div().w(px(CONTROL)).flex().flex_shrink_0().justify_center()
}
fn edit_slot() -> Div {
    div().w(px(26.)).flex().flex_shrink_0().justify_center()
}

fn name_cell(wrap: bool) -> Div {
    div()
        .w_full()
        .min_w_0()
        .when(wrap, |d| d.whitespace_normal())
        .when(!wrap, |d| d.truncate().text_ellipsis_middle())
}

fn changed_span(original: &str, proposed: &str) -> std::ops::Range<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    let equal_bytes = |a: &str, b: &str, reverse: bool| {
        let left = a.graphemes(true);
        let right = b.graphemes(true);
        if reverse {
            left.rev()
                .zip(right.rev())
                .take_while(|(x, y)| x == y)
                .map(|(s, _)| s.len())
                .sum::<usize>()
        } else {
            left.zip(right)
                .take_while(|(x, y)| x == y)
                .map(|(s, _)| s.len())
                .sum::<usize>()
        }
    };
    let start = equal_bytes(original, proposed, false);
    let suffix = equal_bytes(&original[start..], &proposed[start..], true);
    start..proposed.len() - suffix
}

impl Browser {
    fn review_row(&self, pos: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let b = &self.bulk;
        let Some(index) = b.review.source(pos) else {
            return div().into_any_element();
        };
        let Some(row) = b.preview.as_ref().and_then(|r| r.lines.get(index)) else {
            return div().into_any_element();
        };
        // Reflect the draft in the wrapped row as it is typed. It never
        // replaces the checked proposal until the user accepts the edit.
        let draft = b
            .edit
            .as_ref()
            .filter(|(i, _)| *i == index)
            .map(|(_, field)| field.read(cx).value());
        let proposal = draft.as_deref().unwrap_or(&row.proposed);
        let modified = proposal != row.proposed;
        // A pasted rule can expand a rejected name to thousands of glyphs.
        // Even 255 three-byte UTF-16 units fit in this display budget. Only
        // shorten invalid input, never change the actual candidate or editor.
        let shortened;
        let name = if proposal.len() > 1024 {
            let boundary = proposal.floor_char_boundary(768);
            shortened = format!("{}…", &proposal[..boundary]);
            shortened.as_str()
        } else {
            proposal
        };
        let changed = row.old != name;
        let manual = b.exceptions.contains_key(&index);
        let selected = b.review.cursor == Some(index);
        let editable = b.can_review();
        let wrap = b.review.wrap || draft.is_some();
        let issue = if modified { None } else { row.issue.as_deref() };
        let folder = if b.review.multiple_folders {
            b.paths
                .get(index)
                .and_then(|path| Path::new(path).parent())
                .map(|parent| parent.display().to_string())
        } else {
            None
        };
        let color = if issue.is_some() {
            p.danger
        } else if changed {
            p.active
        } else {
            p.dim
        };
        let new_name = if changed && issue.is_none() {
            let range = changed_span(&row.old, name);
            let style = HighlightStyle {
                color: Some(p.active),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            };
            StyledText::new(name.to_owned())
                .with_highlights((!range.is_empty()).then_some((range, style)))
                .into_any_element()
        } else {
            name.to_owned().into_any_element()
        };
        div()
            .id(("rename-item", index))
            .w_full()
            .flex()
            .items_start()
            .px_2()
            .py(px(5.))
            .border_b_1()
            .border_color(p.divider)
            .text_size(px(BODY))
            .line_height(px(LINE))
            .when(selected, |d| d.bg(p.selected))
            .when(!selected && editable, |d| d.hover(move |d| d.bg(p.over)))
            .child(row_number((index + 1).to_string()).text_color(p.subtle))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(if changed { p.dim } else { p.ink })
                    .child(name_cell(wrap).child(row.old.clone()))
                    .when_some(folder, |d, folder| {
                        d.child(
                            div()
                                .text_size(px(META))
                                .text_color(p.subtle)
                                .truncate()
                                .text_ellipsis_middle()
                                .child(folder),
                        )
                    }),
            )
            .child(
                arrow_slot()
                    .text_color(color)
                    .when(changed || issue.is_some(), |d| {
                        d.child(
                            glyph(if issue.is_some() {
                                "\u{e7ba}"
                            } else {
                                "\u{e72a}"
                            })
                            .text_size(px(META)),
                        )
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .text_color(if changed { p.ink } else { p.dim })
                    .when(!name.is_empty(), |d| {
                        d.child(name_cell(wrap).child(new_name))
                    })
                    .when_some(issue, |d, message| {
                        d.child(
                            div()
                                .text_size(px(META))
                                .whitespace_normal()
                                .text_color(p.danger)
                                .child(message.to_owned()),
                        )
                    }),
            )
            .child(
                edit_slot()
                    .text_color(if manual { p.active } else { p.subtle })
                    .child(glyph(if manual { "\u{e73e}" } else { "\u{e70f}" }).text_size(px(META))),
            )
            .when(editable, |d| {
                d.role(Role::Button)
                    .aria_label(format!("{} {}", t("编辑名称", "Edit name"), row.old))
                    .on_click(cx.listener(move |s, _, w, cx| s.edit_exception(index, w, cx)))
            })
            .when(!wrap || b.review.multiple_folders, |d| {
                let path = b.paths[index].clone();
                let proposed = name.to_owned();
                d.tooltip(move |w, cx| Tooltip::new(format!("{path}\n{proposed}")).build(w, cx))
            })
            .when(wrap && !b.review.multiple_folders && editable, |d| {
                d.tooltip(|w, cx| {
                    Tooltip::new(format!("{}  F2", t("编辑名称", "Edit name"))).build(w, cx)
                })
            })
            .into_any_element()
    }

    pub(super) fn review_table(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let b = &self.bulk;
        let review = &b.review;
        let mut table = div()
            .id("rename-review")
            .role(Role::List)
            .aria_label(t("重命名预览", "Rename preview"))
            .when(b.can_review(), |v| {
                v.track_focus(&review.list_focus)
                    .tab_index(0)
                    .focus_visible(move |d| d.border_color(p.active))
            })
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(p.edge)
            .overflow_hidden()
            .child(self.rename_table_head(p, cx));
        if review.scroll.item_count() == 0 {
            let text = if review.pending {
                t("正在检查所选项目…", "Checking selected items…").to_string()
            } else {
                b.error.clone()
            };
            return table.child(
                div()
                    .flex()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .p_3()
                    .text_color(if review.pending { p.dim } else { p.danger })
                    .child(text),
            );
        }
        let rows = gpui::list(
            review.scroll.clone(),
            cx.processor(move |s, pos, _, cx| s.review_row(pos, p, cx)),
        )
        .size_full();
        table = table.child(
            div()
                .id("rename-rows")
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .when(!b.error.is_empty(), |v| v.opacity(0.58))
                .child(rows)
                .child(Scrollbar::vertical(&review.scroll).viewport_from_layout()),
        );
        table
    }
}

#[cfg(test)]
mod tests {
    use super::changed_span;
    #[test]
    fn highlights_do_not_split_combining_marks_or_emoji() {
        for (from, to, expected) in [
            ("报告.pdf", "归档-报告.pdf", "归档-"),
            ("封面.jpg", "封面_001.jpg", "_001"),
            ("example.xlsx", "example.xlsx", ""),
            ("draft-final", "draft", ""),
            ("cafe.txt", "café.txt", "é"),
            ("📷.png", "👨‍👩‍👧‍👦.png", "👨‍👩‍👧‍👦"),
            ("a", "aaa", "aa"),
            ("", "青屿", "青屿"),
        ] {
            assert_eq!(&to[changed_span(from, to)], expected);
        }
    }
}
