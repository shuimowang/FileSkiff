use super::super::{
    appearance::{BODY, LINE, META},
    data::label,
};
use super::*;

fn caption(r: &Running) -> &'static str {
    let v = &r.snapshot;
    if r.stopped || v["cancelled"] == true {
        t("正在取消…", "Cancelling…")
    } else if v["conflict"].is_object() {
        t("有同名项目", "Name conflict")
    } else if v["paused"] == true {
        t("已暂停", "Paused")
    } else if r.job.check.as_ref().is_some_and(|check| check.active()) {
        t("正在核对项目…", "Verifying items…")
    } else if v["shell"] == true {
        t("由 Windows 处理", "Handled by Windows")
    } else if v.is_null() {
        t("准备中", "Preparing")
    } else {
        t("进行中", "In progress")
    }
}
fn action_button(
    id: &'static str,
    label: &'static str,
    p: Palette,
    primary: bool,
) -> Stateful<Div> {
    action(id, label, p, primary).h(px(31.)).px_3()
}
fn title(info: &Info, tag: &'static str, color: Hsla, p: Palette) -> Div {
    let name = Path::new(&info.source)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(&info.source);
    let count = info.count;
    let label = if count <= 1 {
        format!("{}   {}", info.kind.title(), name)
    } else {
        format!(
            "{}   {}  ·  {}",
            info.kind.title(),
            name,
            crate::i18n::fmt!("{count} 项","{count} items";count)
        )
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .h(px(24.))
        .flex_none()
        .child(glyph(info.kind.icon()).text_color(p.subtle))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(BODY))
                .child(label),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(META))
                .text_color(color)
                .flex()
                .items_center()
                .gap(px(6.))
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(tag),
        )
}
fn paths(info: &Info, p: Palette) -> Div {
    let mut view = div()
        .flex()
        .flex_col()
        .gap_1()
        .text_size(px(META))
        .text_color(p.dim);
    for (label, dir) in [
        (
            if info.count > 1 {
                t("首项", "First item")
            } else {
                t("来源", "From")
            },
            &info.source,
        ),
        (t("目标", "To"), &info.dest),
    ] {
        let tip = dir.clone();
        view = view.child(
            div()
                .id(label)
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(progress::label_width())
                        .flex_none()
                        .text_color(p.subtle)
                        .child(label),
                )
                .child(div().truncate().min_w_0().flex_1().child(dir.clone()))
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
        );
    }
    view
}
fn card(id: usize, p: Palette) -> Stateful<Div> {
    div()
        .id(("task", id))
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .p_4()
        .border_1()
        .border_color(p.edge)
        .bg(p.group)
        .rounded(px(9.))
}

fn metrics(r: &Running) -> String {
    let v = &r.snapshot;
    let mut text = vec![];
    let (total, completed) = (number(v, "total"), processed(v));
    if total > 0 {
        text.push(format!(
            "{} / {}",
            bytes(completed.min(total)),
            bytes(total)
        ))
    } else if completed > 0 {
        text.push(bytes(completed))
    }
    let groups = number(v, "groups");
    let count = number(v, "count");
    if groups > 1 {
        text.push(format!(
            "{} / {}",
            (number(v, "published") + 1).min(groups),
            groups
        ));
    } else if count > 1 {
        let n = number(v, "completed").min(count);
        text.push(crate::i18n::fmt!("{n} / {count} 项","{n} / {count} items";n,count));
    }
    let speed = r.meter.data_rate();
    if !blocked(v) && speed > 0. {
        text.push(format!("{}/s", bytes(speed as u64)));
        if total > completed && speed > 1. {
            let left = ((total - completed) as f64 / speed).ceil() as u64;
            if (1..=86400).contains(&left) {
                let time = if left < 3600 {
                    format!("{}:{:02}", left / 60, left % 60)
                } else {
                    format!("{}:{:02}:{:02}", left / 3600, (left / 60) % 60, left % 60)
                };
                text.push(crate::i18n::fmt!("约剩 {time}","About {time} left";time));
            }
        }
    }
    text.join("   ·   ")
}

impl Center {
    pub(in super::super) fn badge(&self) -> (String, bool) {
        let name = t("任务", "Tasks");
        if let Some(r) = &self.running {
            let v = &r.snapshot;
            let state = if v["conflict"].is_object() || v["paused"] == true {
                caption(r).to_owned()
            } else if let Some(value) = progress::percentage(fraction(v)) {
                value
            } else {
                (self.waiting.len() + 1).to_string()
            };
            (format!("{name}  {state}"), v["conflict"].is_object())
        } else {
            let unseen = self.unseen_failures();
            if unseen != 0 {
                (format!("{name}  {} {unseen}", t("失败", "Failed")), true)
            } else {
                (name.to_owned(), false)
            }
        }
    }

    fn waiting_row(&self, info: &Info, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let id = info.id;
        let from = Path::new(&info.source)
            .parent()
            .and_then(Path::to_str)
            .unwrap_or(&info.source);
        let route = format!("{}  →  {}", label(from), label(&info.dest));
        let tip = format!("{}\n→  {}", info.source, info.dest);
        div()
            .id(("task", id))
            .h(px(54.))
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .rounded_md()
            .border_1()
            .border_color(p.edge)
            .bg(p.group)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(title(info, t("等待中", "Queued"), p.dim, p))
                    .child(
                        div()
                            .id("route")
                            .ml(px(23.))
                            .text_size(px(META))
                            .text_color(p.dim)
                            .truncate()
                            .child(route)
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                    ),
            )
            .child(
                action_button("remove", t("移出队列", "Remove from queue"), p, false)
                    .on_click(cx.listener(move |s, _, _, cx| s.remove(id, cx))),
            )
    }

    fn transfer_display(r: &Running, compact: bool) -> Option<progress::Display> {
        let v = &r.snapshot;
        let kind = r.job.info.kind;
        if !matches!(kind, Kind::Copy | Kind::Move)
            || v["shell"] == true
            || v["conflict"].is_object()
        {
            return None;
        }
        let all = number(v, "count");
        let skipped = number(v, "skipped");
        let total = number(v, "total");
        let done = number(v, "completed");
        let count = all.saturating_sub(skipped);
        let copied = processed(v);
        let checking = v.is_null() || all == 0 || r.job.check.as_ref().is_some_and(|c| c.active());
        let fraction = if !checking { fraction(v) } else { None };
        let finishing = !checking && (fraction == Some(1.) || (count > 0 && done == count));
        let title = if r.stopped || blocked(v) {
            caption(r)
        } else if checking {
            t("正在准备…", "Preparing…")
        } else if finishing {
            t("正在收尾…", "Finishing…")
        } else if kind == Kind::Move {
            t("正在移动", "Moving")
        } else {
            t("正在复制", "Copying")
        };
        let item = v["name"].as_str().filter(|n| !n.is_empty()).unwrap_or({
            if r.job.info.count == 1 {
                &r.job.info.source
            } else {
                ""
            }
        });
        Some(progress::Display {
            title: title.to_owned(),
            item: item.to_owned(),
            done,
            total: if all == 0 {
                r.job.info.count as u64
            } else {
                count
            },
            bytes: copied,
            total_bytes: (total > 0).then_some(total),
            fraction,
            by_bytes: total > 0,
            paused: v["paused"] == true,
            finishing: finishing || r.stopped,
            skipped,
            amount_label: Some(t("已复制", "Copied")),
            destination: if compact {
                r.job.info.dest.clone()
            } else {
                String::new()
            },
            ..Default::default()
        })
    }
    fn controls(&self, r: &Running, p: Palette, cx: &Context<Self>, mut controls: Div) -> Div {
        let id = r.job.info.id;
        let v = &r.snapshot;
        let paused = v["paused"] == true;
        if !r.stopped && v["canPause"] == true {
            controls = controls.child(
                action(
                    "pause",
                    if paused {
                        t("继续", "Resume")
                    } else {
                        t("暂停", "Pause")
                    },
                    p,
                    paused,
                )
                .cursor_default()
                .tab_index(0)
                .focus_visible(move |el| el.border_color(if paused { p.ink } else { p.active }))
                .on_click(cx.listener(move |s, _, _, cx| s.change(id, "pause", cx))),
            );
        }
        if !r.stopped && v["canCancel"] == true {
            controls = controls.child(
                progress::control("cancel", t("取消任务", "Cancel task"), p)
                    .on_click(cx.listener(move |s, _, _, cx| s.change(id, "cancel", cx))),
            );
        }
        controls
    }

    fn float_job(&self) -> Option<&Running> {
        self.running.as_ref().filter(|r| {
            !r.hidden
                && r.meter.elapsed() >= progress::SHOW_AFTER
                && matches!(r.job.info.kind, Kind::Copy | Kind::Move)
                && r.snapshot["shell"] != true
                && !r.snapshot["conflict"].is_object()
        })
    }
    pub(in super::super) fn hide_float(&mut self, cx: &mut Context<Self>) -> bool {
        if self.float_job().is_none() {
            return false;
        }
        if let Some(r) = self.running.as_mut() {
            r.hidden = true;
        }
        cx.notify();
        true
    }

    pub(in super::super) fn floating(
        &self,
        w: &Window,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let r = self.float_job()?;
        let id = r.job.info.id;
        let display = Self::transfer_display(r, true)?;
        let leading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                progress::control("hide-float", t("收起", "Hide"), p)
                    .tooltip(super::super::view::hint(t("收起", "Hide"), "Esc"))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.running.as_ref().is_some_and(|r| r.job.info.id == id) {
                            s.hide_float(cx);
                        }
                    })),
            )
            .child(
                progress::control("expand-tasks", t("任务", "Tasks"), p)
                    .tooltip(super::super::view::hint(t("任务", "Tasks"), "F12"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Attention))),
            )
            .child(div().flex_1());
        Some(progress::floating(
            &display,
            &r.meter,
            self.controls(r, p, cx, leading),
            w,
            p,
        ))
    }

    fn progress(&self, r: &Running, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let id = r.job.info.id;
        let v = &r.snapshot;
        let paused = v["paused"] == true;
        let conflict = &v["conflict"];
        let tone = if conflict.is_object() || paused {
            p.warning
        } else {
            p.active
        };
        if let Some(display) = Self::transfer_display(r, false) {
            return card(id, p)
                .child(display.render(&r.meter, p))
                .child(paths(&r.job.info, p))
                .child(self.controls(r, p, cx, div().flex().items_center().gap_2().justify_end()));
        }
        let mut active = card(id, p)
            .child(title(&r.job.info, caption(r), tone, p))
            .child(paths(&r.job.info, p));
        if let Some(f) = fraction(v) {
            active = active.child(
                div()
                    .h(px(5.))
                    .rounded_full()
                    .my_1()
                    .bg(p.divider)
                    .child(div().h_full().w(relative(f)).rounded_full().bg(tone)),
            );
        }
        let mut controls = div().flex().items_center().gap_2().child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_color(p.dim)
                .text_size(px(META))
                .child(metrics(r)),
        );
        controls = self.controls(r, p, cx, controls);
        if v["shell"] == true {
            active = active.child(div().text_size(px(META)).text_color(p.dim).child(t(
                "如需中止，请使用 Windows 文件操作窗口。",
                "To stop this operation, use the Windows file dialog.",
            )));
        } else if let Some(name) = v["name"]
            .as_str()
            .filter(|s| !s.is_empty() && (r.job.info.count != 1 || number(v, "count") > 1))
        {
            active = active.child(div().truncate().text_size(px(META)).child(name.to_owned()));
        }
        active = active.child(controls);
        if let Some(target) = conflict["target"].as_str() {
            let src = conflict["sourceInfo"].as_str().unwrap_or_default();
            let dst = conflict["targetInfo"].as_str().unwrap_or_default();
            let info = if src.is_empty() || dst.is_empty() {
                conflict["source"].as_str().unwrap_or_default().to_owned()
            } else {
                format!(
                    "{}   {src}      {}   {dst}",
                    t("来源", "From"),
                    t("目标", "To")
                )
            };
            let name = Path::new(target)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let question = crate::i18n::fmt!("目标中已有「{name}」","“{name}” already exists";name);
            let mut answers = div().flex().items_center().gap_2().flex_wrap();
            let checked = r.all;
            if r.job.info.count > 1 {
                answers = answers.child(
                    div()
                        .id("all-conflicts")
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .child(
                            glyph(if checked { "\u{e73a}" } else { "\u{e739}" })
                                .text_color(p.active),
                        )
                        .child(t(
                            "应用到本次所有冲突",
                            "Apply to all conflicts in this task",
                        ))
                        .on_click(cx.listener(move |s, _, _, cx| s.change(id, "all", cx))),
                );
            }
            answers = answers
                .child(div().flex_1())
                .child(
                    action_button("skip", t("跳过", "Skip"), p, false)
                        .on_click(cx.listener(move |s, _, _, cx| s.change(id, "skip", cx))),
                )
                .child(
                    action_button("keep", t("保留两者", "Keep both"), p, true)
                        .on_click(cx.listener(move |s, _, _, cx| s.change(id, "keep", cx))),
                );
            active = active.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(p.divider)
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .truncate()
                            .child(question),
                    )
                    .child(div().text_size(px(META)).line_clamp(2).child(info))
                    .child(div().text_size(px(META)).text_color(p.dim).child(t(
                        "保留两者会给新项目自动编号。已有内容不会被覆盖。",
                        "Keep both adds a number to the new item. Existing items stay intact.",
                    )))
                    .child(answers),
            );
        }
        active
    }
    fn history_card(&self, receipt: &Receipt, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let name = receipt.outcome.label();
        let tone = match receipt.outcome {
            ResultKind::Complete => p.active,
            ResultKind::Partial => p.warning,
            ResultKind::Cancelled => p.dim,
            ResultKind::Failed => p.danger,
        };
        let mut result = card(receipt.info.id, p)
            .child(title(&receipt.info, name, tone, p))
            .child(paths(&receipt.info, p));
        if receipt.outcome != ResultKind::Complete {
            result = result.child(
                div()
                    .text_size(px(META))
                    .text_color(tone)
                    .child(receipt.detail.clone()),
            );
        }
        let secs = receipt.took.as_secs_f64();
        let dest = receipt.info.dest.clone();
        let targets = receipt.outputs.clone();
        let folder = Path::new(&receipt.info.source)
            .parent()
            .map(|v| v.to_string_lossy().to_string());
        let mut actions = div().flex().items_center().gap_2().justify_end().child(
            div()
                .flex_1()
                .text_color(p.dim)
                .text_size(px(META))
                .child(if secs == 0. {
                    String::new()
                } else {
                    if secs < 1. {
                        format!("{} ms", receipt.took.as_millis().max(1))
                    } else {
                        format!("{secs:.1} s")
                    }
                }),
        );
        if let Some(id) = receipt.recovery.filter(|id| files::can_review_copy(*id)) {
            actions = actions.child(
                action_button(
                    "review-incomplete",
                    t("查看未完成项", "Review incomplete items"),
                    p,
                    true,
                )
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::ReviewCopy(id)))),
            );
        }
        if let Some(folder) = folder {
            let source = receipt.info.source.clone();
            let label = if receipt.info.count > 1 {
                t("定位首项", "Show first item")
            } else {
                t("定位来源", "Show source")
            };
            actions = actions.child(action_button("source", label, p, false).on_click(
                cx.listener(move |_, _, _, cx| {
                    cx.emit(Event::Location(folder.clone(), vec![source.clone()]))
                }),
            ));
        }
        actions = actions.child(
            action_button("results", t("打开目标目录", "Open destination"), p, false).on_click(
                cx.listener(move |_, _, _, cx| {
                    cx.emit(Event::Location(dest.clone(), targets.clone()))
                }),
            ),
        );
        result.child(actions)
    }
    fn tab(
        &self,
        section: Section,
        title: &'static str,
        n: usize,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let selected = section == self.section;
        let color = if section == Section::Failed {
            p.danger
        } else if selected {
            p.active
        } else {
            p.dim
        };
        div()
            .id(("task-filter", section as usize))
            .role(Role::Button)
            .aria_label(title)
            .aria_selected(selected)
            .h(px(31.))
            .px_3()
            .flex()
            .items_center()
            .rounded_md()
            .cursor_pointer()
            .text_color(color)
            .when(selected, |d| d.bg(p.soft).font_weight(FontWeight::MEDIUM))
            .hover(move |d| d.bg(if selected { p.soft } else { p.over }))
            .child(format!("{title}  {n}"))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.show(section);
                cx.notify();
            }))
    }
}
impl Render for Center {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let active = self.waiting.len() + self.running.is_some() as usize;
        let heading = div()
            .h(px(58.))
            .px_5()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .child(glyph("\u{e896}").text_color(p.subtle))
            .child(
                div()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("文件操作中心", "File operations")),
            )
            .child(div().flex_1())
            .child(
                icon_button("hide-tasks", "\u{e711}", p)
                    .tooltip(crate::native_picker::view::hint(
                        t("收起任务中心", "Hide file operations"),
                        "Esc / F12",
                    ))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Close))),
            );
        let failures = self
            .history
            .iter()
            .filter(|r| r.outcome == ResultKind::Failed)
            .count();
        let mut tools = div()
            .flex()
            .items_center()
            .h(px(42.))
            .px_5()
            .gap_1()
            .flex_none()
            .child(self.tab(Section::Active, t("当前任务", "Active"), active, p, cx))
            .child(self.tab(
                Section::History,
                t("本次记录", "This session"),
                self.history.len(),
                p,
                cx,
            ))
            .when(failures > 0, |d| {
                d.child(self.tab(Section::Failed, t("失败", "Failed"), failures, p, cx))
            })
            .child(div().flex_1());
        if self.section == Section::History && !self.history.is_empty() {
            tools = tools.child(
                action_button("clear", t("清除记录", "Clear list"), p, false).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.history.clear();
                        s.show(Section::Active);
                        cx.notify();
                    }),
                ),
            );
        }
        let mut content = div().flex().flex_col().px_5().pt_3().pb_5().gap_2();
        if self.section != Section::Active {
            for row in self
                .history
                .iter()
                .filter(|r| self.section.shows(r.outcome))
            {
                content = content.child(self.history_card(row, p, cx));
            }
        } else {
            if let Some(job) = self.running.as_ref() {
                content = content.child(self.progress(job, p, cx));
            }
            for row in &self.waiting {
                content = content.child(self.waiting_row(&row.info, p, cx));
            }
        }
        if if self.section != Section::Active {
            self.history.is_empty()
        } else {
            !self.busy()
        } {
            content = content.child(
                div()
                    .flex()
                    .h(px(260.))
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .text_color(p.dim)
                    .child(
                        glyph("\u{e8fd}")
                            .text_size(px(32.))
                            .line_height(px(38.))
                            .text_color(p.subtle),
                    )
                    .child(
                        div()
                            .text_color(p.ink)
                            .font_weight(FontWeight::MEDIUM)
                            .child(if self.section != Section::Active {
                                t("本次还没有完成的任务", "No tasks finished this session")
                            } else {
                                t("当前没有文件任务", "No active tasks")
                            }),
                    )
                    .child(div().text_size(px(META)).child(t(
                        "复制、移动、压缩和解压任务会显示在这里。",
                        "Copy, move, archive and extract tasks appear here.",
                    ))),
            );
        }
        let note = if self.closing {
            t(
                "还有未完成的文件任务。请先完成或取消，再关闭窗口。",
                "Finish or cancel pending tasks before closing this window.",
            )
        } else if self.section != Section::Active {
            t(
                "只保留最近 40 条。清除记录不会删除文件。",
                "Only the last 40 tasks are shown. Clearing this list keeps your files.",
            )
        } else if self.can_pause().is_some() {
            t(
                "空格暂停或继续，Esc 收起。收起后任务继续。",
                "Space pauses or resumes. Esc hides this panel without stopping the task.",
            )
        } else {
            t(
                "任务按顺序执行。收起后仍会继续。",
                "Tasks run in order and continue when this panel is hidden.",
            )
        };
        div()
            .id("operations-center")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .bg(Palette::new(true).panel.opacity(0.56))
            .text_size(px(BODY))
            .line_height(px(LINE))
            .text_color(p.ink)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded_xl()
                    .shadow_lg()
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.edge)
                    .w(px(732.))
                    .h(px(646.))
                    .max_w(relative(0.965))
                    .max_h(relative(0.96))
                    .child(heading)
                    .child(tools)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .child(
                                div()
                                    .id("task-scroll")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll)
                                    .child(content),
                            )
                            .child(Scrollbar::vertical(&self.scroll).viewport_from_layout()),
                    )
                    .child(
                        div()
                            .h(px(43.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_5()
                            .border_t_1()
                            .border_color(p.divider)
                            .bg(p.chrome)
                            .rounded_b_xl()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(META))
                                    .text_color(if self.closing { p.danger } else { p.dim })
                                    .child(note),
                            )
                            .child(
                                action_button("collapse", t("收起", "Hide"), p, false)
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Close))),
                            ),
                    ),
            )
    }
}
