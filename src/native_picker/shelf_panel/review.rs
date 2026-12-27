//! Review stale references outside the normal list and its file actions.
use super::*;

impl Browser {
    fn review_problem(&mut self, cx: &mut Context<Self>) {
        if self.saving || self.busy || self.ops.active() {
            return;
        }
        let Some(problem) = self.shelf_panel.problems.get(self.shelf_panel.current) else {
            return;
        };
        if !problem.reviewable {
            return;
        }
        let (id, path, revision) = (problem.id, problem.path.clone(), self.shelf_panel.revision);
        self.saving = true;
        let ticket = self.generation;
        let task = cx.background_spawn(async move { crate::shelf::review(revision, id, &path) });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.saving = false;
                if s.generation == ticket
                    && s.shelf_panel.revision == revision
                    && s.shelf_panel
                        .problems
                        .get(s.shelf_panel.current)
                        .is_some_and(|p| p.id == id)
                {
                    match result {
                        Ok(review) => s.shelf_panel.review = Some(review),
                        Err(e) => s.notify_operation(e, true, cx),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn apply_review(&mut self, cx: &mut Context<Self>) {
        if self.saving || self.busy || self.ops.active() {
            return;
        }
        let Some(review) = self.shelf_panel.review.take() else {
            return;
        };
        self.saving = true;
        let task = cx.background_spawn(async move { review.confirm() });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let updated = task.await;
            let _ = this.update(cx, |s, cx| {
                s.saving = false;
                match updated {
                    Ok(_) => s.notify_operation(
                        t("已更新暂存项。", "Shelf item updated.").to_owned(),
                        false,
                        cx,
                    ),
                    Err(e) => s.notify_operation(e, true, cx),
                }
                cx.emit(PaneEvent::ShelfUpdated(false));
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn problem_panel(&self, problem: &Problem, p: Palette, cx: &Context<Self>) -> Div {
        let panel = &self.shelf_panel;
        let issues = panel.problems.len();
        let current = panel.current;
        let ready = !self.saving && !self.ops.active() && !self.busy;
        let reviewing = panel.review.is_some();
        let mut heading = div()
            .flex()
            .items_center()
            .gap_1()
            .child(glyph("\u{e7ba}").text_size(px(14.)).text_color(p.warning))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.warning)
                    .child(
                        crate::i18n::fmt!("{issues} 项已变化或不可用","{issues} changed or unavailable";issues),
                    ),
            );
        if issues > 1 && ready && !reviewing {
            heading = heading.child(div().text_color(p.dim).child(format!(
                "{}/{}",
                current + 1,
                issues
            )));
            for (id, icon, label, next) in [
                (
                    "problem-back",
                    "\u{e76b}",
                    t("上一项", "Previous item"),
                    false,
                ),
                ("problem-next", "\u{e76c}", t("下一项", "Next item"), true),
            ] {
                heading = heading.child(
                    icon_button(id, icon, p)
                        .w(px(24.))
                        .h(px(24.))
                        .tooltip(view::hint(label, ""))
                        .on_click(cx.listener(move |b, _, _, cx| {
                            cx.stop_propagation();
                            let count = b.shelf_panel.problems.len();
                            if count != 0 {
                                b.shelf_panel.current = if next {
                                    (current + 1) % count
                                } else {
                                    (current + count - 1) % count
                                };
                                cx.notify()
                            }
                        })),
                );
            }
            heading = heading.child(
                icon_button("remove-stale", "\u{e75c}", p)
                    .h(px(24.))
                    .w(px(24.))
                    .tooltip(view::hint(t("移除失效引用", "Remove stale references"), ""))
                    .on_click(cx.listener(|s, _, _, cx| {
                        cx.stop_propagation();
                        s.shelf_panel.confirm = Some(Removal::Unavailable);
                        cx.notify();
                    })),
            );
        }
        let mut body = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .px_3()
            .py_2()
            .bg(p.group)
            .text_size(px(12.))
            .line_height(px(18.))
            .child(heading)
            .child(
                div()
                    .id("problem-file")
                    .truncate()
                    .text_ellipsis_middle()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink)
                    .child(data::label(&problem.path).to_owned())
                    .tooltip(view::fixed_hint(problem.path.clone(), "")),
            )
            .child(div().text_color(p.dim).child(problem.issue.clone()));
        if let Some(parent) = Path::new(&problem.path).parent() {
            body = body.child(
                div()
                    .truncate()
                    .text_ellipsis_middle()
                    .text_color(p.subtle)
                    .child(parent.to_string_lossy().into_owned()),
            );
        }
        let mut buttons = div()
            .mt_1()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .justify_end();
        if let Some(review) = &panel.review {
            let item = review.entry();
            for (title, size, time) in [
                (t("收录时", "When added"), problem.size, problem.modified),
                (t("当前", "Now on disk"), item.size, item.modified),
            ] {
                let size = size
                    .map(view::bytes)
                    .unwrap_or_else(|| t("文件夹", "Folder").into());
                let modified = data::local_timestamp(time, true);
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_color(p.dim).min_w(px(57.)).child(title))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(format!("{size}  ·  {modified}")),
                        ),
                );
            }
            body = body.child(div().text_color(p.warning).child(t(
                "使用此路径现在的项目？请先核对内容。",
                "Use the item now at this path? Check it before proceeding.",
            )));
            buttons = buttons
                .child(
                    action("abort-review", t("取消", "Cancel"), p, false)
                        .h(px(28.))
                        .on_click(cx.listener(|s, _, _, cx| {
                            cx.stop_propagation();
                            s.shelf_panel.review = None;
                            cx.notify()
                        })),
                )
                .child(
                    action(
                        "confirm-review",
                        t("使用当前项目", "Use current item"),
                        p,
                        true,
                    )
                    .h(px(28.))
                    .on_click(cx.listener(|s, _, _, cx| {
                        cx.stop_propagation();
                        s.apply_review(cx)
                    })),
                );
        } else if ready {
            let id = problem.id;
            let revision = panel.revision;
            let path = problem.path.clone();
            let missing = problem.missing;
            buttons = buttons
                .child(
                    icon_button("reveal-problem", "\u{e8da}", p)
                        .tooltip(view::hint(t("定位来源", "Show source"), ""))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(parent) = Path::new(&path).parent() {
                                cx.emit(PaneEvent::ShelfFolder(
                                    parent.to_string_lossy().into_owned(),
                                    (!missing).then(|| path.clone()),
                                ));
                            }
                        })),
                )
                .child(div().flex_1())
                .child(
                    action("forget-problem", t("移除", "Remove"), p, false)
                        .h(px(28.))
                        .px_2()
                        .tooltip(view::hint(t("从暂存移除", "Remove from shelf"), ""))
                        .on_click(cx.listener(move |s, _, _, cx| {
                            cx.stop_propagation();
                            s.mutate_shelf(
                                json!({"action":"remove","revision":revision,"ids":[id]}),
                                false,
                                cx,
                            )
                        })),
                );
            if problem.reviewable {
                buttons = buttons.child(
                    action("review-problem", t("重新收录", "Update item"), p, true)
                        .h(px(28.))
                        .px_2()
                        .on_click(cx.listener(|s, _, _, cx| {
                            cx.stop_propagation();
                            s.review_problem(cx)
                        })),
                );
            }
        } else {
            buttons = buttons.child(
                div()
                    .text_color(p.dim)
                    .child(t("正在核对项目…", "Verifying items…")),
            );
        }
        body.child(buttons)
    }
}
