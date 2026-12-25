//! Review persisted and interrupted copies. A retry request contains only the
//! journal ID, revision and explicitly selected failure IDs. The recovery
//! backend owns the actual paths, signatures and destination handles.
use super::*;

#[derive(Default)]
pub(super) struct Review {
    id: u64,
    data: Value,
    checked: BTreeSet<u64>,
    scroll: UniformListScrollHandle,
}
fn eligible(data: &Value) -> BTreeSet<u64> {
    data["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["retryable"] == true)
        .filter_map(|r| r["id"].as_u64())
        .collect()
}
fn plan(review: &Review) -> Option<(Vec<String>, String, Value)> {
    let data = &review.data;
    if data["id"].as_u64() != Some(review.id)
        || review.checked.is_empty()
        || !review.checked.is_subset(&eligible(data))
    {
        return None;
    }
    let revision = data["revision"].as_u64()?;
    let destination = data["destination"].as_str()?.to_string();
    let paths = data["items"]
        .as_array()?
        .iter()
        .filter(|r| {
            r["id"]
                .as_u64()
                .is_some_and(|id| review.checked.contains(&id))
        })
        .map(|r| r["path"].as_str().map(String::from))
        .collect::<Option<Vec<_>>>()?;
    if paths.len() != review.checked.len() {
        return None;
    }
    Some((
        paths,
        destination,
        json!({"id":review.id,"revision":revision,"ids":review.checked}),
    ))
}

impl Browser {
    pub(super) fn review_copies(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.journal.open || self.journal.loading || self.journal.applying {
            return;
        }
        let past = self
            .journal
            .review
            .take()
            .filter(|r| r.id == id && !r.data.is_null())
            .map(|r| r.checked);
        self.journal.review = Some(Review {
            id,
            ..Default::default()
        });
        self.journal.loading = true;
        self.journal.feedback.clear();
        self.journal.warning = false;
        cx.notify();
        let job = cx
            .background_executor()
            .spawn(async move { files::copy_failures(&json!({"id":id})) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                s.journal.loading = false;
                if !s.journal.open {
                    return;
                }
                let Some(review) = s.journal.review.as_mut().filter(|r| r.id == id) else {
                    return;
                };
                match result {
                    Ok(data) => {
                        review.checked = eligible(&data);
                        if let Some(previous) = past {
                            review.checked.retain(|id| previous.contains(id));
                        }
                        review.data = data;
                    }
                    Err(error) => {
                        s.journal.warning = true;
                        s.journal.feedback = error;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn commit_retry(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.journal.open || self.journal.loading || self.journal.applying {
            return;
        }
        let Some(center) = self.ops.center.clone() else {
            return;
        };
        let Some((paths, destination, req)) = self.journal.review.as_ref().and_then(plan) else {
            return;
        };
        let ticket = tasks::Ticket::retry_copy(&paths, destination, req);
        self.journal.review = None;
        self.close_journal(w, cx);
        center.update(cx, |queue, cx| queue.enqueue(ticket, cx));
    }
    pub(super) fn copy_review_panel(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let journal = &self.journal;
        let review = journal.review.as_ref().unwrap();
        let data = &review.data;
        let id = review.id;
        let enabled = eligible(data);
        let chosen = review.checked.len();
        let all = chosen == enabled.len() && chosen != 0;
        let can_submit = chosen > 0 && !journal.loading;
        let dest = route(data, "destination");
        let n = data["items"].as_array().map_or(0, Vec::len);
        let title = t("未完成的复制", "Incomplete copies");
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                icon_button("copy-back", "\u{e72b}", p)
                    .tooltip(crate::native_picker::view::hint(t("后退", "Back"), "Esc"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.journal_back(cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(!data.is_null(), |d| {
                d.child(
                    div()
                        .text_color(p.dim)
                        .child(format!("{} / {}", data["completed"], data["total"])),
                )
            })
            .child(
                icon_button("copy-reload", "\u{e72c}", p)
                    .tooltip(|w, cx| Tooltip::new(t("重新检查", "Recheck")).build(w, cx))
                    .on_click(cx.listener(move |s, _, _, cx| s.review_copies(id, cx))),
            )
            .child(
                icon_button("copy-close", "\u{e711}", p)
                    .tooltip(crate::native_picker::view::hint(t("关闭", "Close"), ""))
                    .on_click(cx.listener(|s, _, w, cx| s.close_journal(w, cx))),
            );
        let list = uniform_list(
            "copy-failures",
            n,
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                range
                    .filter_map(|index| {
                        let state = s.journal.review.as_ref()?;
                        let row = state.data["items"].get(index)?;
                        let key = row["id"].as_u64()?;
                        let checked = state.checked.contains(&key);
                        let selectable = row["retryable"] == true;
                        let full = route(row, "path");
                        let why = route(row, "reason");
                        let detail = format!("{full}\n{why}");
                        Some(
                            div()
                                .id(("copy-row", index))
                                .flex()
                                .w_full()
                                .gap_2()
                                .items_center()
                                .px_3()
                                .h(px(56.))
                                .when(index > 0, |d| d.border_t_1().border_color(p.divider))
                                .when(checked, |d| d.bg(p.selected))
                                .child(
                                    glyph(if checked {
                                        "\u{e73a}"
                                    } else if selectable {
                                        "\u{e739}"
                                    } else {
                                        "\u{e7ba}"
                                    })
                                    .text_color(if checked {
                                        p.active
                                    } else {
                                        p.dim
                                    }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .gap_1()
                                        .child(div().truncate().child(full))
                                        .child(
                                            div()
                                                .text_size(px(META))
                                                .text_color(if selectable {
                                                    p.dim
                                                } else {
                                                    p.danger
                                                })
                                                .truncate()
                                                .child(why),
                                        ),
                                )
                                .when(!selectable, |d| {
                                    d.child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(p.dim)
                                            .child(t("需重新选择", "Reselect")),
                                    )
                                })
                                .when(selectable, |d| {
                                    d.cursor_pointer()
                                        .hover(move |d| d.bg(if checked { p.soft } else { p.over }))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            if let Some(r) = &mut s.journal.review {
                                                if !r.checked.remove(&key) {
                                                    r.checked.insert(key);
                                                }
                                                cx.notify();
                                            }
                                        }))
                                })
                                .tooltip(move |w, cx| Tooltip::new(detail.clone()).build(w, cx)),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&review.scroll)
        .size_full();
        let omitted = data["omitted"].as_u64().unwrap_or_default();
        let hint = if journal.loading {
            t("正在读取…", "Loading…").to_string()
        } else if !journal.feedback.is_empty() {
            journal.feedback.clone()
        } else if omitted > 0 {
            crate::i18n::fmt!("另有 {omitted} 项需要重新选择。","Reselect {omitted} more items at the source.";omitted)
        } else {
            t(
                "仅重试勾选项，已完成的文件会保留。",
                "Only checked items will be retried. Completed files are kept.",
            )
            .into()
        };
        let footer = div()
            .flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .id("copy-all")
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_color(if enabled.is_empty() { p.dim } else { p.active })
                    .child(glyph(if all { "\u{e73a}" } else { "\u{e739}" }))
                    .child(format!(
                        "{}  {chosen}/{}",
                        t("全选", "Select all"),
                        enabled.len()
                    ))
                    .when(!enabled.is_empty(), |d| {
                        d.cursor_pointer().on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(r) = s.journal.review.as_mut() {
                                r.checked = if all {
                                    BTreeSet::new()
                                } else {
                                    enabled.clone()
                                };
                                cx.notify();
                            }
                        }))
                    }),
            )
            .child(div().flex_1())
            .child(
                super::super::view::action(
                    "copy-submit",
                    t("重试所选项", "Retry selected"),
                    p,
                    true,
                )
                .when(!can_submit, |d| d.opacity(0.42).cursor_default())
                .when(can_submit, |d| {
                    d.on_click(cx.listener(|s, _, w, cx| s.commit_retry(w, cx)))
                }),
            );
        let panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .w(px(628.))
            .h(px(378.))
            .max_w(relative(0.97))
            .max_h(relative(0.96))
            .p_4()
            .rounded_xl()
            .shadow_lg()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(BODY))
            .line_height(px(LINE))
            .child(heading)
            .child(
                div()
                    .id("copy-target")
                    .text_color(p.dim)
                    .truncate()
                    .child(format!("{}  {dest}", t("目标", "Destination")))
                    .tooltip(move |w, cx| Tooltip::new(dest.clone()).build(w, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(p.edge)
                    .bg(p.group)
                    .rounded_md()
                    .overflow_hidden()
                    .child(list),
            )
            .child(
                div()
                    .id("copy-message")
                    .text_size(px(12.))
                    .truncate()
                    .text_color(if journal.warning || omitted != 0 {
                        p.danger
                    } else {
                        p.dim
                    })
                    .child(hint.clone())
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
            )
            .child(footer);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(Palette::new(true).panel.opacity(0.56))
            .flex()
            .justify_center()
            .items_center()
            .child(panel)
            .into_any_element()
    }
    pub(super) fn journal_back(&mut self, cx: &mut Context<Self>) {
        if self.journal.loading {
            return;
        }
        self.journal.review = None;
        self.journal.feedback.clear();
        self.journal.warning = false;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn only_checked_retryable_ids_reach_the_backend() {
        let mut review = Review {
            id: 7,
            data: json!({"id":7,"revision":42,"destination":"dest","items":[
            {"id":1,"path":"a","retryable":true},{"id":2,"path":"b","retryable":false},{"id":4,"path":"c","retryable":true}]}),
            ..Default::default()
        };
        assert!(plan(&review).is_none());
        review.checked.insert(2);
        assert!(plan(&review).is_none());
        review.checked = BTreeSet::from([4]);
        let (paths, destination, request) = plan(&review).unwrap();
        assert_eq!(paths, vec!["c"]);
        assert_eq!(destination, "dest");
        assert_eq!(request, json!({"id":7,"revision":42,"ids":[4]}));
        review.id = 9;
        assert!(plan(&review).is_none());
    }
}
