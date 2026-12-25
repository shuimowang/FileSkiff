// Only unsuccessful entries get a retry button. A retry carries the identity
// captured by recycling::run, so it cannot remove a replacement at this path.
struct RecycleReview {
    failures: Vec<Value>,
    pos: usize,
    owners: Vec<Value>,
    confirm: Option<String>,
    message: String,
}

impl Browser {
    fn recycle_native(
        &mut self,
        paths: Vec<String>,
        tokens: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        if self.ops.active() || paths.is_empty() {
            return;
        }
        self.ops.pending = Some(t("正在删除…", "Deleting…"));
        let work = cx
            .background_executor()
            .spawn(async move { files::recycle(&paths, tokens.as_deref()) });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.ops.pending = None;
                cx.emit(PaneEvent::Refresh);
                match result {
                    Err(e) => {
                        s.notify_operation(e.clone(), true, cx);
                        if let Some(r) = s.ops.failures.as_mut() {
                            r.message = e;
                        }
                    }
                    Ok(mut data) => {
                        let mut pending = s
                            .ops
                            .failures
                            .take()
                            .map(|mut r| {
                                r.failures.remove(r.pos);
                                r.failures
                            })
                            .unwrap_or_default();
                        let message = recycle_result(&data).err();
                        if let Value::Array(mut bad) = data["failures"].take() {
                            bad.append(&mut pending);
                            pending = bad;
                        }
                        if pending.is_empty() {
                            s.notify_operation(
                                t("已移至回收站", "Moved to the Recycle Bin").into(),
                                false,
                                cx,
                            );
                        } else {
                            s.ops.failures = Some(RecycleReview {
                                failures: pending,
                                pos: 0,
                                owners: vec![],
                                confirm: None,
                                message: message.unwrap_or_default(),
                            });
                            s.check_owner(0, None, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn check_owner(&mut self, index: usize, release: Option<String>, cx: &mut Context<Self>) {
        if self.ops.active() {
            return;
        }
        let Some(r) = &mut self.ops.failures else {
            return;
        };
        let Some(item) = r.failures.get(index) else {
            return;
        };
        if release.is_some() && r.confirm.as_ref() != release.as_ref() {
            return;
        }
        r.pos = index;
        r.confirm = None;
        r.owners.clear();
        r.message.clear();
        cx.notify();
        let Some(id) = item["retry"].as_str().map(str::to_owned) else {
            return;
        };
        let path = PathBuf::from(item["path"].as_str().unwrap_or_default());
        self.ops.pending = Some(t("正在检查占用…", "Checking file use…"));
        let task = cx.background_executor().spawn(async move {
            let message = match release {
                Some(ticket) => match crate::lock_info::release(&path, &id, &ticket) {
                    Ok(v) if v["released"] == true => {
                        t("占用已解除，可以重试。", "File released. You can retry.").to_string()
                    }
                    Ok(_) => t(
                        "请先在占用程序中保存或关闭文件。",
                        "Save or close the file in the other app.",
                    )
                    .to_string(),
                    Err(e) => e,
                },
                None => String::new(),
            };
            (crate::lock_info::inspect(&path, &id), message)
        });
        cx.spawn(async move |this, cx| {
            let (owners, message) = task.await;
            let _ = this.update(cx, |s, cx| {
                s.ops.pending = None;
                if let Some(r) = &mut s.ops.failures {
                    r.owners = owners;
                    r.message = message;
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn review_overlay(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let r = self.ops.failures.as_ref().unwrap();
        let n = r.pos;
        let size = r.failures.len();
        let item = &r.failures[n];
        let busy = self.ops.active();
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px(515.))
            .max_w(relative(0.94))
            .rounded_lg()
            .bg(p.bg)
            .p_5()
            .gap_3()
            .text_color(p.ink)
            .text_size(px(appearance::BODY))
            .line_height(px(appearance::LINE))
            .shadow_lg()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(glyph("\u{e7ba}").text_color(p.danger))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(16.))
                            .line_height(px(22.))
                            .child(t("未能移入回收站", "Could not recycle")),
                    )
                    .child(
                        div()
                            .text_size(px(appearance::META))
                            .text_color(p.dim)
                            .child(format!("{} / {size}", n + 1)),
                    ),
            )
            .child(
                div()
                    .bg(p.group)
                    .rounded_md()
                    .p_2()
                    .child(item["path"].as_str().unwrap_or_default().to_string()),
            )
            .child(
                div()
                    .text_color(p.dim)
                    .child(item["reason"].as_str().unwrap_or_default().to_string()),
            );
        for (i, owner) in r.owners.iter().take(4).enumerate() {
            let title = owner["title"]
                .as_str()
                .or_else(|| owner["name"].as_str())
                .unwrap_or_default()
                .to_string();
            let mut row = div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().min_w_0().flex_1().truncate().child(title));
            if let Some(ticket) = owner["ticket"].as_str().map(str::to_string)
                && !busy
                && self.session.roots.is_empty()
            {
                let armed = r.confirm.as_deref() == Some(&ticket);
                let label = if armed {
                    t("确认请求关闭", "Confirm close request")
                } else {
                    t("请求关闭窗口", "Request window close")
                };
                row = row.child(
                    div()
                        .id(("request-close", i))
                        .role(Role::Button)
                        .aria_label(label)
                        .flex_none()
                        .hover(move |el| el.bg(p.over))
                        .when(armed, |el| el.font_weight(FontWeight::SEMIBOLD))
                        .text_color(if armed { p.danger } else { p.active })
                        .child(label)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            if armed {
                                s.check_owner(n, Some(ticket.clone()), cx)
                            } else if let Some(review) = s.ops.failures.as_mut() {
                                review.confirm = Some(ticket.clone());
                                cx.notify();
                            }
                        })),
                );
            }
            panel = panel.child(row);
        }
        if r.confirm.is_some() {
            panel = panel.child(div().text_color(p.danger).child(t(
                "请先保存工作。仅请求正常关闭窗口，不强制结束进程。",
                "Save your work first. This requests a normal window close.",
            )));
        }
        if let Some(label) = self.ops.pending {
            panel = panel.child(label)
        } else if !r.message.is_empty() {
            panel = panel.child(r.message.clone())
        }
        let mut footer = div().flex().items_center().gap_2();
        if size > 1 {
            for (id, icon, to, label) in [
                (
                    "prev",
                    "\u{e76b}",
                    (n + size - 1) % size,
                    t("上一项", "Previous item"),
                ),
                ("next", "\u{e76c}", (n + 1) % size, t("下一项", "Next item")),
            ] {
                footer = footer.child(
                    icon_button(id, icon, p)
                        .tooltip(crate::native_picker::view::hint(label, ""))
                        .on_click(cx.listener(move |s, _, _, cx| s.check_owner(to, None, cx))),
                );
            }
        }
        footer = footer.child(div().flex_1()).child(
            action("close-review", t("关闭", "Close"), p, false)
                .when(busy, |el| el.opacity(0.45).cursor_default())
                .tooltip(crate::native_picker::view::hint(t("关闭", "Close"), "Esc"))
                .on_click(cx.listener(|s, _, _, cx| {
                    if !s.ops.active() {
                        s.ops.failures = None;
                        cx.notify();
                    }
                })),
        );
        if let Some(stamp) = item["retry"].as_str().map(str::to_owned)
            && !busy
        {
            let path = item["path"].as_str().unwrap_or_default().to_string();
            footer = footer
                .child(
                    action("refresh-owner", t("刷新", "Refresh"), p, false)
                        .on_click(cx.listener(move |s, _, _, cx| s.check_owner(n, None, cx))),
                )
                .child(
                    action("retry-delete", t("重试", "Retry"), p, true).on_click(cx.listener(
                        move |s, _, _, cx| {
                            s.recycle_native(vec![path.clone()], Some(vec![stamp.clone()]), cx)
                        },
                    )),
                );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000063))
            .child(panel.child(footer))
            .into_any_element()
    }
}
