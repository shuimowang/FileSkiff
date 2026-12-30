// Only unsuccessful entries get a retry button. A retry carries the identity
// captured by recycling::run, so it cannot remove a replacement at this path.
struct RecycleReview {
    failures: Vec<Value>,
    totals: RecycleTotals,
    pos: usize,
    owners: Vec<Value>,
    confirm: Option<String>,
    message: String,
}

#[derive(Default)]
struct RecycleTotals {
    completed: usize,
    bytes: u64,
    unknown: usize,
    estimated: bool,
    skipped: u64,
}
impl RecycleTotals {
    // Retries only touch failed roots. Keep the batch result independent of
    // lock-owner refreshes, which clear the transient review message.
    fn add(&mut self, snap: &files::recycling::Snapshot, skipped: u64) {
        self.completed = self.completed.saturating_add(snap.completed);
        self.bytes = self.bytes.saturating_add(snap.bytes);
        self.unknown = self.unknown.saturating_add(snap.completed_unknown);
        self.estimated |= snap.estimated && snap.completed > 0;
        self.skipped = self.skipped.saturating_add(skipped);
    }
    fn description(&self, failures: usize) -> String {
        let mut details = Vec::new();
        if self.completed > 0 {
            details.push(format!(
                "{} {}",
                t("已移至回收站", "Moved to the Recycle Bin"),
                super::view::item_count(self.completed)
            ));
            if self.unknown == 0 || self.bytes > 0 {
                let mark = if self.unknown > 0 {
                    "≥ "
                } else if self.estimated {
                    "≈ "
                } else {
                    ""
                };
                details.push(format!("{mark}{}", super::view::bytes(self.bytes)));
            }
        }
        if failures > 0 {
            let n = failures;
            details.push(crate::i18n::fmt!("{n} 项失败","{n} failed";n));
        }
        if self.skipped > 0 {
            let n = self.skipped;
            details.push(
                crate::i18n::fmt!("已停止，剩余 {n} 项未处理","Stopped with {n} items left";n),
            );
        }
        details.join(" · ")
    }
}

struct RecycleTask {
    worker: files::recycling::Progress,
    meter: progress::Meter,
    hidden: bool,
    id: u64,
}
impl Browser {
    pub(super) fn recycle_badge(&self) -> Option<String> {
        let j = self.ops.recycle.as_ref()?;
        if j.meter.elapsed() < progress::SHOW_AFTER {
            return None;
        }
        let v = j.worker.snapshot();
        if v.stopping {
            return Some(t("正在停止…", "Stopping…").to_owned());
        }
        if v.total == 0 || v.checked < v.total {
            return Some(t("正在核对…", "Checking…").to_owned());
        }
        Some(format!(
            "{}  {}/{}",
            t("移入回收站", "Move to Recycle Bin"),
            v.completed,
            v.total
        ))
    }
    pub(super) fn show_recycle(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.ops.recycle.as_mut() {
            job.hidden = false;
            cx.notify();
        }
    }
    fn recycle_progress(&self, w: &Window, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let job = self.ops.recycle.as_ref()?;
        if job.meter.elapsed() < progress::SHOW_AFTER {
            return None;
        }
        let status = job.worker.snapshot();
        let id = job.id;
        let checking = status.total == 0 || status.checked < status.total;
        let fraction = if checking {
            None
        } else if status.total == 1 && status.completed == 0 {
            status.shell_fraction.filter(|n| *n > 0. && *n < 1.)
        } else {
            Some(status.completed as f32 / status.total.max(1) as f32)
        };
        let title = if status.stopping {
            t("正在停止…", "Stopping…")
        } else if checking {
            t("正在核对项目…", "Verifying items…")
        } else {
            t("正在移入回收站", "Moving to Recycle Bin")
        };
        if job.hidden {
            let anchor = point(
                w.viewport_size().width - px(16.),
                w.viewport_size().height - px(46.),
            );
            let text = progress::percentage(fraction)
                .map(|percent| format!("{title}   {percent}"))
                .unwrap_or_else(|| title.into());
            let badge = progress::control("expand-recycle", t("查看进度", "Show progress"), p)
                .ml_3()
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(j) = s.ops.recycle.as_mut().filter(|j| j.id == id) {
                        j.hidden = false;
                        cx.notify();
                    }
                }));
            let short = div()
                .id("recycle-status")
                .occlude()
                .flex()
                .items_center()
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(p.edge)
                .bg(p.bg)
                .shadow_md()
                .child(text)
                .child(badge);
            return Some(
                deferred(
                    anchored()
                        .position(anchor)
                        .anchor(Anchor::BottomRight)
                        .snap_to_window_with_margin(px(8.))
                        .child(short),
                )
                .with_priority(2)
                .into_any_element(),
            );
        }
        let display = progress::Display {
            title: title.to_owned(),
            item: status.name,
            done: status.completed as u64,
            total: status.total as u64,
            bytes: status.bytes,
            total_bytes: Some(status.total_bytes),
            partial: status.unknown > 0 || checking,
            partial_done: status.completed_unknown > 0,
            checking: checking.then_some(status.checked as u64),
            estimated: status.estimated,
            failed: status.failed as u64,
            fraction,
            finishing: status.stopping,
            amount_label: Some(if checking {
                t("大小", "Size")
            } else {
                t("已移入", "Recycled")
            }),
            ..Default::default()
        };
        let mut controls = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                progress::control("hide-recycle", t("收起", "Hide"), p)
                    .tooltip(super::view::hint(t("收起", "Hide"), "Esc"))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if let Some(j) = s.ops.recycle.as_mut().filter(|j| j.id == id) {
                            j.hidden = true;
                            s.focus.focus(w, cx);
                            cx.notify();
                        }
                    })),
            )
            .child(div().flex_1());
        if !status.stopping {
            controls = controls.child(
                progress::control("stop-recycle", t("停止", "Stop"), p)
                    .tooltip(super::view::hint(
                        t(
                            "停止后续操作，保留已移入回收站的项目",
                            "Stop remaining work and keep items already recycled",
                        ),
                        "",
                    ))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if let Some(j) = s.ops.recycle.as_ref().filter(|j| j.id == id) {
                            j.worker.cancel();
                            s.focus.focus(w, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        Some(progress::floating(&display, &job.meter, controls, w, p))
    }

    fn recycle_native(
        &mut self,
        paths: Vec<String>,
        tokens: Option<Vec<String>>,
        cx: &mut Context<Self>,
    ) {
        if self.ops.active() || paths.is_empty() {
            return;
        }
        self.ops.pending = Some(t("正在移入回收站", "Moving to Recycle Bin"));
        let progress = files::recycling::Progress::default();
        if tokens.is_none() {
            for &index in &self.selected {
                if let Some(folder_sizes::Reading::Complete { bytes, .. }) =
                    self.folder_reading(index)
                {
                    progress.estimate(&self.rows[index].path, bytes);
                }
            }
        }
        let retry = tokens.is_some();
        self.ops.serial = self.ops.serial.wrapping_add(1);
        let id = self.ops.serial;
        self.ops.recycle = Some(RecycleTask {
            worker: progress.clone(),
            meter: progress::Meter::default(),
            hidden: false,
            id,
        });
        cx.spawn(async move |this, cx| {
            let mut previous = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if !this
                    .update(cx, |s, cx| {
                        let Some(j) = s.ops.recycle.as_mut().filter(|j| j.id == id) else {
                            return false;
                        };
                        let snap = j.worker.snapshot();
                        j.meter.record(snap.completed as u64, snap.bytes, false);
                        let key = (snap.completed, snap.stopping);
                        if j.meter.elapsed() >= progress::SHOW_AFTER
                            && (!j.hidden || previous != Some(key))
                        {
                            previous = Some(key);
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        let work = cx.background_executor().spawn(async move {
            files::recycling::run_with_progress(&paths, tokens.as_deref(), &progress)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                let Some(task) = s.ops.recycle.take() else {
                    return;
                };
                let snap = task.worker.snapshot();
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
                        let skipped = data["skipped"].as_u64().unwrap_or(0);
                        if retry && skipped > 0 {
                            if let Some(r) = s.ops.failures.as_mut() {
                                r.message = t("已停止", "Stopped").to_owned();
                            }
                            cx.notify();
                            return;
                        }
                        let mut totals = RecycleTotals::default();
                        let mut pending = s
                            .ops
                            .failures
                            .take()
                            .map(|mut r| {
                                totals = r.totals;
                                r.failures.remove(r.pos);
                                r.failures
                            })
                            .unwrap_or_default();
                        let message = recycle_result(&data).err();
                        if let Value::Array(mut bad) = data["failures"].take() {
                            bad.append(&mut pending);
                            pending = bad;
                        }
                        totals.add(&snap, skipped);
                        if pending.is_empty() {
                            let note = totals.description(0);
                            s.notify_operation(note, false, cx);
                        } else {
                            s.ops.failures = Some(RecycleReview {
                                failures: pending,
                                totals,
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
            .when(r.totals.completed > 0 || r.totals.skipped > 0, |d| {
                d.child(div().text_color(p.dim).child(r.totals.description(size)))
            })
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
