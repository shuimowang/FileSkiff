//! This window's journal is owned by files::operations. Never infer whether a
//! command can be replayed from its filename or from the operation type.
use super::{
    appearance::{BODY, LINE, META},
    view::{Palette, glyph, icon_button},
    *,
};
use gpui_component::tooltip::Tooltip;
mod retry;

#[derive(Default)]
pub(super) struct State {
    requested_copy: Option<u64>,
    review: Option<retry::Review>,
    open: bool,
    loading: bool,
    applying: bool,
    snapshot: Value,
    feedback: String,
    warning: bool,
}
impl State {
    pub(super) fn modal(&self) -> bool {
        self.open
    }
    pub(super) fn active(&self) -> bool {
        self.applying
    }
}

fn items(s: &Value) -> impl Iterator<Item = &Value> {
    s["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["restored"] != true)
}
fn visible_history(s: &Value) -> impl Iterator<Item = &Value> {
    s["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|row| row["restored"] != true || row["copyFailures"].as_u64().unwrap_or(0) > 0)
}
fn available(s: &Value, redo: bool) -> Option<&Value> {
    let (flag, key) = if redo {
        ("canRedo", "redoId")
    } else {
        ("canUndo", "undoId")
    };
    if s["busy"] != false || s[flag] != true {
        return None;
    }
    let id = s[key].as_u64()?;
    items(s).find(|row| row["id"].as_u64() == Some(id))
}
fn choose(s: &Value, redo: bool, displayed: Option<u64>) -> Result<u64, String> {
    if s["busy"] != false {
        return Err(t(
            "请等待文件操作完成。",
            "Wait for file operations to finish.",
        )
        .into());
    }
    let id = available(s, redo).and_then(|v| v["id"].as_u64());
    if displayed.is_some() && displayed != id {
        return Err(t(
            "操作记录已变化，请刷新后重试。",
            "History changed. Refresh and try again.",
        )
        .into());
    }
    let Some(id) = id else {
        return Err(if redo {
            t("没有可重做的操作", "Nothing to redo")
        } else {
            t("没有可撤销的操作", "Nothing to undo")
        }
        .to_owned());
    };
    Ok(id)
}
// A keyboard shortcut must not silently reach past a newer copy or deletion
// and undo an unrelated action. Instead show the exact available candidate.
fn needs_review(s: &Value, id: u64) -> bool {
    items(s).any(|r| {
        r["undone"] != true
            && r["completed"].as_u64().unwrap_or_default() > 0
            && r["id"].as_u64().is_some_and(|n| n > id)
    })
}
fn route(row: &Value, key: &str) -> String {
    row[key].as_str().unwrap_or_default().to_owned()
}
fn leaf(name: &str) -> &str {
    Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(name)
}
fn describe(row: &Value) -> (&'static str, &'static str) {
    match row["kind"].as_str() {
        Some("rename") => (t("重命名", "Rename"), "\u{e8ac}"),
        Some("move") => (t("移动", "Move"), "\u{e8b0}"),
        Some("paste") => (t("粘贴", "Paste"), "\u{e77f}"),
        Some("recycle") => (t("移入回收站", "Move to Recycle Bin"), "\u{e74d}"),
        Some("copy") => (t("复制", "Copy"), "\u{e8c8}"),
        _ => (t("操作记录", "File history"), "\u{e81c}"),
    }
}
fn status() -> Result<Value, String> {
    // Native startup calls set_copy_storage with its own scoped profile.
    files::operations(&json!({"action":"status"}))
}

#[derive(Default)]
struct ResultView {
    snapshot: Value,
    feedback: String,
    warning: bool,
    show: bool,
    reveal: Option<String>,
    refresh: bool,
}

fn run(action: Option<(bool, Option<u64>)>) -> ResultView {
    let read = if action.is_none() {
        files::operations(&json!({"action":"status","restore":true}))
    } else {
        status()
    };
    let first = match read {
        Ok(state) => state,
        Err(err) => {
            return ResultView {
                feedback: err,
                warning: true,
                ..Default::default()
            };
        }
    };
    let mut report = ResultView {
        snapshot: first,
        ..Default::default()
    };
    let Some((redo, displayed)) = action else {
        return report;
    };
    let id = match choose(&report.snapshot, redo, displayed) {
        Ok(id) => id,
        Err(err) => {
            report.warning = true;
            report.feedback = err;
            return report;
        }
    };
    if !redo && displayed.is_none() && needs_review(&report.snapshot, id) {
        report.show = true;
        report.warning = true;
        report.feedback = t(
            "最近的操作不能撤销，请确认下方的项目。",
            "The latest operation is not reversible. Check the item before undoing.",
        )
        .into();
        return report;
    }
    let Some(item) = available(&report.snapshot, redo) else {
        return report;
    };
    let to = route(item, if redo { "target" } else { "source" });
    let verb = if redo { "redo" } else { "undo" };
    // The backend rechecks this ID, permissions, source identity and collision
    // safety under its journal lock. Never replay by path or call clear.
    report.refresh = true;
    match files::operations(&json!({"action":verb,"id":id})) {
        Ok(updated) => {
            report.snapshot = updated;
            let label = if redo {
                t("已重做", "Redone")
            } else {
                t("已撤销", "Undone")
            };
            report.feedback = format!("{label} · {}", leaf(&to));
            if Path::new(&to).is_absolute() {
                report.reveal = Some(to);
            }
        }
        Err(err) => {
            report.snapshot = status().unwrap_or_default();
            report.warning = true;
            report.feedback = err;
        }
    }
    report
}

impl Browser {
    pub(super) fn open_copy_record(&mut self, id: u64, w: &mut Window, cx: &mut Context<Self>) {
        self.journal_open(w, cx);
        if self.journal.open && self.journal.loading {
            self.journal.requested_copy = Some(id);
        }
    }
    pub(super) fn journal_open(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.mode != Mode::Browse || self.journal.loading || self.journal.applying {
            return;
        }
        self.journal.requested_copy = None;
        self.journal.review = None;
        self.journal.open = true;
        self.ops.dismiss_menu();
        self.focus.focus(w, cx);
        self.journal_run(None, cx);
    }
    fn journal_run(&mut self, action: Option<(bool, Option<u64>)>, cx: &mut Context<Self>) {
        if self.journal.loading || self.journal.applying {
            return;
        }
        self.journal.loading = action.is_none();
        self.journal.applying = action.is_some();
        self.journal.feedback.clear();
        self.journal.warning = false;
        cx.notify();
        let job = cx.background_executor().spawn(async move { run(action) });
        cx.spawn(async move |this, cx| {
            let report = job.await;
            let _ = this.update(cx, |s, cx| {
                s.journal.applying = false;
                s.journal.loading = false;
                s.journal.open |= report.show;
                s.journal.snapshot = report.snapshot;
                if s.journal.open {
                    s.journal.warning = report.warning;
                    s.journal.feedback = report.feedback;
                    if let Some(id) = s.journal.requested_copy.take() {
                        if visible_history(&s.journal.snapshot).any(|item| {
                            item["id"].as_u64() == Some(id)
                                && item["copyFailures"].as_u64().unwrap_or(0) > 0
                        }) {
                            s.review_copies(id, cx);
                        } else if !s.journal.warning {
                            s.journal.warning = true;
                            s.journal.feedback = t(
                                "该批次已完成或记录已清除。",
                                "This batch has finished or its record was cleared.",
                            )
                            .into();
                        }
                    }
                } else if !report.feedback.is_empty() {
                    s.notify_operation(report.feedback, report.warning, cx);
                }
                if let Some(path) = report.reveal {
                    cx.emit(PaneEvent::Reveal(vec![path]));
                } else if report.refresh {
                    cx.emit(PaneEvent::Refresh);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn close_journal(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.journal.applying {
            return;
        }
        self.journal.requested_copy = None;
        self.journal.review = None;
        self.journal.open = false;
        self.journal.snapshot = Value::Null;
        self.focus.focus(w, cx);
        cx.notify();
    }
    pub(super) fn journal_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session.mode != Mode::Browse {
            return false;
        }
        if self.journal.open {
            if e.keystroke.key == "escape" {
                if self.journal.review.is_some() {
                    self.journal_back(cx)
                } else {
                    self.close_journal(w, cx);
                }
            }
            cx.stop_propagation();
            return true;
        }
        let m = e.keystroke.modifiers;
        if !(m.control && !m.alt && !m.shift && self.focus.is_focused(w)) {
            return false;
        }
        let redo = match e.keystroke.key.as_str() {
            "z" => false,
            "y" => true,
            _ => return false,
        };
        if !e.is_held && !self.saving && !self.creating && !self.ops.modal() && !self.ops.active() {
            self.journal_run(Some((redo, None)), cx);
        }
        cx.stop_propagation();
        true
    }

    pub(super) fn journal_overlay(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = &self.journal;
        if !state.open {
            return None;
        }
        let p = Palette::new(self.session.dark);
        if state.review.is_some() {
            return Some(self.copy_review_panel(p, cx));
        }
        let locked = state.loading || state.applying;
        let head = div()
            .flex()
            .gap_2()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("操作记录", "File history")),
            )
            .child(
                icon_button("history-refresh", "\u{e72c}", p)
                    .tooltip(crate::native_picker::view::hint(t("刷新", "Refresh"), ""))
                    .when(!locked, |d| {
                        d.on_click(cx.listener(|s, _, w, cx| s.journal_open(w, cx)))
                    }),
            )
            .child(
                icon_button("history-close", "\u{e711}", p)
                    .tooltip(crate::native_picker::view::hint(t("关闭", "Close"), "Esc"))
                    .on_click(cx.listener(|s, _, w, cx| s.close_journal(w, cx))),
            );
        let mut actions = div().flex().gap_2();
        for redo in [false, true] {
            let candidate = available(&state.snapshot, redo);
            let id = candidate.and_then(|row| row["id"].as_u64());
            let (key, icon, title) = if redo {
                ("history-redo", "\u{e7a6}", t("重做", "Redo"))
            } else {
                ("history-undo", "\u{e7a7}", t("撤销", "Undo"))
            };
            let path = candidate
                .map(|row| route(row, if redo { "source" } else { "target" }))
                .unwrap_or_default();
            let name = if path.is_empty() {
                t("暂无可用操作", "Nothing available").to_string()
            } else {
                leaf(&path).to_owned()
            };
            let enabled = id.is_some() && !locked;
            actions = actions.child(
                div()
                    .id(key)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .h(px(39.))
                    .rounded_md()
                    .bg(if enabled { p.soft } else { p.group })
                    .text_color(if enabled { p.active } else { p.subtle })
                    .child(glyph(icon))
                    .child(title)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(META))
                            .text_color(if enabled { p.ink } else { p.dim })
                            .child(name),
                    )
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(move |d| d.bg(p.over))
                            .tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx))
                            .on_click(
                                cx.listener(move |s, _, _, cx| s.journal_run(Some((redo, id)), cx)),
                            )
                    }),
            );
        }
        let mut list = div()
            .id("history-records")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .bg(p.group)
            .border_1()
            .border_color(p.edge)
            .rounded_md();
        if visible_history(&state.snapshot).next().is_none() {
            list = list.child(
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.dim)
                    .flex_col()
                    .gap_2()
                    .when(!locked, |d| {
                        d.child(
                            glyph("\u{e81c}")
                                .text_color(p.subtle)
                                .text_size(px(28.))
                                .line_height(px(34.)),
                        )
                    })
                    .child(if locked {
                        t("正在读取…", "Loading…")
                    } else {
                        t("暂无操作记录", "No operations yet")
                    }),
            );
        }
        for (n, row) in visible_history(&state.snapshot).enumerate() {
            let failures = row["copyFailures"].as_u64().unwrap_or(0);
            let receipt = row["id"].as_u64().filter(|_| failures > 0);
            let (kind, icon) = describe(row);
            let src = route(row, "source");
            let target = route(row, "target");
            let route = if target.is_empty() {
                src.clone()
            } else {
                format!("{src} → {target}")
            };
            let failure = row["error"].as_str().filter(|s| !s.is_empty());
            let note = if let Some(msg) = failure {
                format!("{route}\n{msg}")
            } else {
                route.clone()
            };
            let (status, color) = if row["undone"] == true {
                (t("已撤销", "Undone"), p.dim)
            } else {
                match row["state"].as_str() {
                    Some("done") => (t("完成", "Done"), p.active),
                    Some("partial") => (t("部分完成", "Partial"), p.warning),
                    Some("cancelled") => (t("已取消", "Cancelled"), p.dim),
                    _ => (t("失败", "Failed"), p.danger),
                }
            };
            let count = row["count"].as_u64().unwrap_or(0);
            let result = if count > 1 {
                format!("{} / {count}  {status}", row["completed"])
            } else {
                status.to_owned()
            };
            list = list.child(
                div()
                    .id(("history-row", n))
                    .flex()
                    .gap_3()
                    .px_3()
                    .h(px(54.))
                    .items_center()
                    .when(n > 0, |d| d.border_t_1().border_color(p.divider))
                    .hover(move |d| d.bg(p.over))
                    .child(glyph(icon).w(px(16.)).flex_none().text_color(p.subtle))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .flex_1()
                            .gap_1()
                            .child(div().truncate().child(format!("{kind}  ·  {}", leaf(&src))))
                            .child(
                                div()
                                    .text_size(px(META))
                                    .text_color(if failure.is_some() { p.danger } else { p.dim })
                                    .truncate()
                                    .child(failure.map(String::from).unwrap_or(route)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .items_end()
                            .text_size(px(META))
                            .child(div().text_color(color).child(result))
                            .child(
                                div()
                                    .text_color(p.dim)
                                    .child(data::modified(row["time"].as_i64())),
                            ),
                    )
                    .when_some(receipt, |d, id| {
                        d.child(
                            div()
                                .id(("retry-review", n))
                                .flex()
                                .items_center()
                                .gap_1()
                                .h(px(30.))
                                .px_2()
                                .rounded_md()
                                .bg(p.soft)
                                .text_color(p.active)
                                .text_size(px(12.))
                                .child(glyph("\u{e72c}"))
                                .child(format!(
                                    "{} ({failures})",
                                    t("查看未完成项", "Review incomplete items")
                                ))
                                .when(!locked, |d| {
                                    d.cursor_pointer().hover(move |d| d.bg(p.over)).on_click(
                                        cx.listener(move |s, _, _, cx| s.review_copies(id, cx)),
                                    )
                                }),
                        )
                    })
                    .tooltip(move |w, cx| Tooltip::new(note.clone()).build(w, cx)),
            );
        }
        let hint = if locked {
            t("正在读取…", "Loading…")
        } else if !state.feedback.is_empty() {
            &state.feedback
        } else if state.snapshot["busy"] == true {
            t(
                "请等待文件操作完成。",
                "Wait for file operations to finish.",
            )
        } else {
            t(
                "单项重命名和经核验的同盘移动可撤销。",
                "Undo is available for single renames and verified moves on the same drive.",
            )
        };
        let details = hint.to_owned();
        let panel = div()
            .flex()
            .flex_col()
            .gap_3()
            .w(px(628.))
            .h(px(394.))
            .max_w(relative(0.97))
            .max_h(relative(0.96))
            .p_4()
            .rounded_xl()
            .shadow_lg()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(BODY))
            .line_height(px(LINE))
            .child(head)
            .child(actions)
            .child(list)
            .child(
                div()
                    .id("history-note")
                    .text_size(px(12.))
                    .truncate()
                    .text_color(if state.warning { p.danger } else { p.dim })
                    .child(hint.to_owned())
                    .tooltip(move |w, cx| Tooltip::new(details.clone()).build(w, cx)),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(Palette::new(true).panel.opacity(0.56))
                .flex()
                .justify_center()
                .items_center()
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{available, choose, needs_review};
    use serde_json::json;
    #[test]
    fn stale_id_and_ineligible_operations_are_refused() {
        let mut status = json!({"busy":false,"canUndo":true,"undoId":3,"canRedo":false,
            "items":[{"id":4,"kind":"recycle","completed":1},{"id":3,"kind":"rename","completed":1}]});
        assert!(needs_review(&status, 3));
        assert!(choose(&status, false, Some(2)).is_err());
        assert!(choose(&status, true, None).is_err());
        assert_eq!(choose(&status, false, Some(3)).unwrap(), 3);
        status["busy"] = true.into();
        assert!(choose(&status, false, None).is_err());
    }
    #[test]
    fn recovery_receipts_are_excluded_from_session_replay() {
        let status = json!({"busy":false,"canUndo":true,"undoId":9,"items":[{"id":9,"restored":true,"completed":1}]});
        assert!(available(&status, false).is_none());
    }
}
