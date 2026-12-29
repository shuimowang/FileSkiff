//! Bulk rule controls and the separate, non-committing single-name editor.
use super::*;

impl Browser {
    pub(super) fn rename_header(&self, p: Palette, narrow: bool, cx: &mut Context<Self>) -> Div {
        let bulk = &self.bulk;
        let enabled = !bulk.running;
        let editing = bulk.edit.is_some();
        let reset = enabled && !editing && bulk.dirty_rules(cx);
        let expanded = bulk.review.expanded;
        let zoom = if expanded {
            t("还原", "Restore")
        } else {
            t("展开", "Expand")
        };
        let close = if editing {
            t("取消", "Cancel")
        } else {
            t("关闭", "Close")
        };
        let collapsed = bulk.review.collapsed;
        let toggle_rules = if collapsed {
            t("展开规则", "Show rules")
        } else {
            t("收起规则", "Hide rules")
        };
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap_2()
            .child(
                div()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("批量重命名", "Batch rename")),
            )
            .child(div().text_color(p.dim).child(item_count(bulk.paths.len())))
            .child(div().flex_1())
            .when(!bulk.exceptions.is_empty() && !editing, |d| {
                d.child(
                    quiet(
                        "remove-overrides",
                        t("重置手动修改", "Reset manual edits"),
                        "",
                        p,
                        enabled,
                    )
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|s, _, _, cx| {
                            s.bulk.exceptions.clear();
                            s.inspect_bulk(cx);
                        }))
                    }),
                )
            })
            .when(!editing, |d| {
                d.child(
                    quiet("reset-rules", t("重置规则", "Reset rules"), "", p, reset)
                        .when(reset, |d| {
                            d.on_click(cx.listener(|s, _, w, cx| s.reset_rules(w, cx)))
                        }),
                )
            })
            .when(!editing, |d| {
                d.child(
                    quiet(
                        if collapsed {
                            "show-rename-rules"
                        } else {
                            "hide-rename-rules"
                        },
                        toggle_rules,
                        if collapsed { "\u{e70d}" } else { "\u{e70e}" },
                        p,
                        enabled,
                    )
                    .when(!narrow, |d| d.px_2().child(toggle_rules))
                    .when(narrow, |d| {
                        d.tooltip(move |w, cx| Tooltip::new(toggle_rules).build(w, cx))
                    })
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|s, _, w, cx| {
                            let review = &mut s.bulk.review;
                            review.collapsed = !review.collapsed;
                            if review.collapsed {
                                review.list_focus.focus(w, cx);
                            } else {
                                s.focus_input(&s.bulk.fields[0], w, cx);
                            }
                            cx.notify();
                        }))
                    }),
                )
            })
            .child(
                quiet(
                    if expanded {
                        "restore-review"
                    } else {
                        "expand-review"
                    },
                    zoom,
                    if expanded { "\u{e923}" } else { "\u{e922}" },
                    p,
                    enabled,
                )
                .tooltip(move |w, cx| Tooltip::new(format!("{zoom}  F11")).build(w, cx))
                .when(enabled, |d| {
                    d.on_click(cx.listener(|s, _, _, cx| {
                        s.bulk.review.expanded = !s.bulk.review.expanded;
                        cx.notify()
                    }))
                }),
            )
            .child(
                quiet(
                    if editing {
                        "cancel-row"
                    } else {
                        "close-review"
                    },
                    close,
                    "\u{e8bb}",
                    p,
                    enabled,
                )
                .tooltip(move |w, cx| Tooltip::new(format!("{close}  Esc")).build(w, cx))
                .when(enabled, |d| {
                    d.on_click(cx.listener(|s, _, w, cx| {
                        if s.bulk.edit.is_some() {
                            s.cancel_row(w, cx)
                        } else {
                            s.close_bulk(w, cx)
                        }
                    }))
                }),
            )
    }

    pub(super) fn rename_rules(&self, p: Palette, narrow: bool, cx: &mut Context<Self>) -> Div {
        let bulk = &self.bulk;
        let enabled = !bulk.running && bulk.edit.is_none();
        let use_name = bulk.numbering != 2;
        let mut fields = div().flex().items_center().gap_3().w_full().flex_shrink_0();
        for (i, label) in [
            t("前缀", "Prefix"),
            t("后缀", "Suffix"),
            t("查找", "Find"),
            t("替换为", "Replace with"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = enabled && (i < 2 || use_name);
            fields = fields.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_color(p.dim)
                    .when(!active, |d| d.opacity(0.55))
                    .child(label)
                    .child(input_field(
                        Input::new(&bulk.fields[i]).disabled(!active),
                        p,
                    )),
            );
        }
        let mut choices = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .bg(p.field)
            .rounded_md()
            .border_1()
            .border_color(p.edge)
            .overflow_hidden();
        for (i, label) in [
            t("关闭", "Off"),
            t("追加编号", "Append to name"),
            t("替换名称", "Replace name"),
        ]
        .into_iter()
        .enumerate()
        {
            let selected = bulk.numbering == i;
            let mut choice = div()
                .id(("numbering", i))
                .role(Role::RadioButton)
                .aria_label(label)
                .aria_toggled(selected.into())
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .h(px(CONTROL - 2.))
                .border_1()
                .border_color(transparent_black())
                .when(i == 0, |d| d.rounded_l_md())
                .when(i == 2, |d| d.rounded_r_md())
                .when(selected, |d| {
                    d.bg(p.soft)
                        .text_color(p.active)
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!selected && enabled, |d| d.hover(move |d| d.bg(p.over)))
                .child(label);
            if enabled {
                choice = choice.on_click(cx.listener(move |b, _, _, cx| {
                    if b.bulk.numbering != i {
                        b.bulk.numbering = i;
                        b.inspect_bulk(cx);
                    }
                }));
            }
            choices = choices.child(interactive(choice, p, enabled));
        }
        let mut sequence = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .child(div().text_color(p.dim).child(t("编号", "Numbering")))
            .child(choices);
        for (i, label, width) in [
            (4, t("起始编号", "Start at"), 88.),
            (5, t("位数", "Digits"), 50.),
        ] {
            let active = enabled && bulk.numbering != 0;
            sequence = sequence.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .ml_1()
                    .text_color(p.dim)
                    .when(!active, |d| d.opacity(0.55))
                    .child(label)
                    .child(div().w(px(width)).child(input_field(
                        Input::new(&bulk.fields[i]).disabled(!active),
                        p,
                    ))),
            );
        }
        let toggles = div()
            .flex()
            .gap_2()
            .items_center()
            .flex_shrink_0()
            .child(
                toggle(
                    "keep",
                    t("保留扩展名", "Keep extensions"),
                    bulk.preserve,
                    p,
                    enabled,
                )
                .when(enabled, |d| {
                    d.on_click(cx.listener(|s, _, _, cx| {
                        s.bulk.preserve = !s.bulk.preserve;
                        s.inspect_bulk(cx)
                    }))
                }),
            )
            .child(
                toggle(
                    "case",
                    t("区分大小写", "Match case"),
                    bulk.sensitive,
                    p,
                    enabled && use_name,
                )
                .when(enabled && use_name, |d| {
                    d.on_click(cx.listener(|s, _, _, cx| {
                        s.bulk.sensitive = !s.bulk.sensitive;
                        s.inspect_bulk(cx)
                    }))
                }),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_shrink_0()
            .child(fields)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .when(narrow, |d| d.flex_col())
                    .when(!narrow, |d| d.items_center().justify_between())
                    .child(sequence)
                    .child(toggles),
            )
    }

    fn review_status(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let b = &self.bulk;
        let jump = b.can_review() && !b.review.conflicts.is_empty();
        let (text, color) = if b.running {
            (t("加载中…", "Loading…").to_string(), p.dim)
        } else if !b.error.is_empty() {
            (b.error.clone(), p.danger)
        } else if !b.dissolve
            && !b.review.pending
            && !b.can_apply()
            && !jump
            && !b.dirty_rules(cx)
            && b.exceptions.is_empty()
        {
            (
                t(
                    "输入规则，或点击一行单独改名。",
                    "Enter a rule or click a row to edit one name.",
                )
                .to_owned(),
                p.dim,
            )
        } else if b.review.pending {
            (
                t("正在检查所选项目…", "Checking selected items…").to_string(),
                p.dim,
            )
        } else {
            (
                b.preview
                    .as_ref()
                    .map(|v| v.summary.clone())
                    .unwrap_or_default(),
                if jump { p.danger } else { p.dim },
            )
        };
        let hint = if jump {
            t(
                "下一处冲突  F3  ·  上一处  Shift+F3",
                "Next conflict  F3  ·  Previous  Shift+F3",
            )
            .into()
        } else {
            text.clone()
        };
        div()
            .id("bulk-status")
            .min_w_0()
            .flex()
            .items_center()
            .gap_1()
            .text_color(color)
            .when(jump, |d| {
                d.tab_index(0)
                    .role(Role::Button)
                    .aria_label(t("下一处冲突", "Next conflict"))
                    .rounded_md()
                    .px_1()
                    .h_7()
                    .hover(move |d| d.bg(p.over))
                    .focus_visible(move |d| d.bg(p.soft))
                    .on_click(cx.listener(|s, _, _, cx| s.jump_conflict(false, cx)))
            })
            .child(div().min_w_0().truncate().child(text))
            .when(jump, |d| {
                d.child(glyph("\u{e76c}").text_size(px(10.)))
                    .child(div().text_size(px(META)).text_color(p.dim).child("F3"))
            })
            .when(!hint.is_empty(), |d| {
                d.tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
            })
    }

    pub(in crate::native_picker::bulk) fn bulk_footer(
        &self,
        p: Palette,
        ready: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let b = &self.bulk;
        let enabled = !b.running;
        let apply = if b.dissolve {
            t("解散", "Dissolve")
        } else {
            t("重命名", "Rename")
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_shrink_0()
            .min_h(px(CONTROL))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .when(!b.dissolve || !b.error.is_empty() || b.running, |d| {
                        d.child(self.review_status(p, cx))
                    }),
            )
            .child(
                interactive(
                    action("bulk-review", t("重新检查", "Recheck"), p, false),
                    p,
                    enabled,
                )
                .when(enabled, |d| {
                    d.on_click(cx.listener(|s, _, _, cx| s.inspect_bulk(cx)))
                }),
            )
            .child(
                interactive(
                    action("bulk-cancel", t("取消", "Cancel"), p, false),
                    p,
                    enabled,
                )
                .when(!b.dissolve, |d| d.track_focus(&b.review.cancel))
                .when(enabled, |d| {
                    d.on_click(cx.listener(|s, _, w, cx| s.close_bulk(w, cx)))
                }),
            )
            .child(
                interactive(
                    action("bulk-apply", apply, p, true).min_w(px(96.)),
                    p,
                    ready,
                )
                .when(ready && !b.dissolve, |d| {
                    d.track_focus(&b.review.commit).tooltip(move |w, cx| {
                        Tooltip::new(format!("{apply}  Ctrl+Enter")).build(w, cx)
                    })
                })
                .when(ready, |d| {
                    d.on_click(cx.listener(|s, _, w, cx| s.apply_bulk(w, cx)))
                }),
            )
    }

    pub(super) fn row_editor(
        &self,
        index: usize,
        input: &Entity<InputState>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let reset = self.bulk.exceptions.contains_key(&index);
        let error = self.edit_error(cx);
        let valid = error.is_none();
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_color(p.dim).child(format!(
                        "#{}   {}",
                        index + 1,
                        t("新名称", "New name")
                    )))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_field(Input::new(input), p)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .when(reset, |d| {
                        d.child(
                            interactive(
                                action("restore-name", t("使用规则", "Use rule"), p, false),
                                p,
                                true,
                            )
                            .on_click(cx.listener(|s, _, w, cx| s.finish_exception(true, w, cx))),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(p.danger)
                            .whitespace_normal()
                            .children(error),
                    )
                    .child(
                        interactive(
                            action("discard-name", t("取消", "Cancel"), p, false),
                            p,
                            true,
                        )
                        .track_focus(&self.bulk.review.cancel)
                        .on_click(cx.listener(|s, _, w, cx| s.cancel_row(w, cx))),
                    )
                    .child(
                        interactive(
                            action("set-name", t("更新预览", "Update preview"), p, true),
                            p,
                            valid,
                        )
                        .when(valid, |d| {
                            d.track_focus(&self.bulk.review.commit).on_click(
                                cx.listener(|s, _, w, cx| s.finish_exception(false, w, cx)),
                            )
                        }),
                    ),
            )
    }
}
