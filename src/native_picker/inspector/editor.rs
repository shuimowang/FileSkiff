//! A local text draft lives in the full viewer. Saving revalidates the original
//! file through the existing revision-aware writer; archive members stay read-only.
use super::*;
use crate::native_picker::folder_dialog;
use crate::native_picker::keys::{self, Scope};
use gpui_component::input::{InputEvent, Textarea, TextareaState};

pub(super) struct Draft {
    input: Entity<TextareaState>,
    previous: Option<FocusHandle>,
    baseline: SharedString,
    confirm: bool,
    saving: bool,
    error: Option<String>,
    exported: Option<(SharedString, String)>,
    destination: Option<Arc<folder_dialog::Lease>>,
}
impl Draft {
    fn preserved(&self, cx: &App) -> bool {
        let current = self.input.read(cx).value();
        current == self.baseline
            || self
                .exported
                .as_ref()
                .is_some_and(|(text, _)| *text == current)
    }
}

impl Inspector {
    pub(in super::super) fn editing(&self) -> bool {
        self.editor.is_some()
    }

    pub(in super::super) fn block_close(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(draft) = &mut self.editor else {
            return false;
        };
        if draft.saving {
            return true;
        }
        if draft.preserved(cx) {
            self.editor = None;
            return false;
        }
        draft.confirm = true;
        cx.notify();
        true
    }
    pub(super) fn editable(&self) -> bool {
        self.member.is_none()
            && self.full.is_some()
            && self.page.text.is_some()
            && self.page.edit_token.is_some()
            && self.row.is_some()
            && !self.loading
    }
    pub(super) fn edit_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.editing() || !self.editable() {
            return;
        }
        let Some(raw) = self.page.text.as_ref() else {
            return;
        };
        let text = raw.replace("\r\n", "\n").replace('\r', "\n");
        let input = cx.new(|cx| TextareaState::new(w, cx).default_value(text));
        let baseline = input.read(cx).value();
        cx.subscribe(&input, |s, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && s.editor
                    .as_ref()
                    .is_some_and(|d| d.exported.is_some() && d.input == input)
            {
                cx.notify();
            }
        })
        .detach();
        self.editor = Some(Draft {
            input: input.clone(),
            previous: w.focused(cx),
            baseline,
            confirm: false,
            saving: false,
            exported: None,
            destination: None,
            error: None,
        });
        input.update(cx, |i, cx| i.focus(w, cx));
        cx.notify();
    }
    fn leave_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.editor.take()
            && let Some(focus) = d.previous
        {
            focus.focus(w, cx);
        }
        cx.notify()
    }
    fn cancel_edit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.editor else { return };
        if d.saving {
            return;
        }
        if d.preserved(cx) {
            let refresh = d.exported.is_some() || d.error.is_some();
            self.leave_editor(w, cx);
            if refresh {
                self.meta = None;
                self.fetch(0, None, cx);
            }
        } else {
            d.confirm = !d.confirm;
            d.input.update(cx, |i, cx| i.focus(w, cx));
            cx.notify()
        }
    }
    fn copy_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.row.as_ref().map(|r| r.path.clone()) else {
            return;
        };
        let Some(d) = &mut self.editor else { return };
        if d.saving || self.member.is_some() {
            return;
        }
        let text = d.input.read(cx).value();
        let content = text.clone();
        let roots = self.roots.clone();
        let lease = Arc::new(folder_dialog::Lease::new());
        let weak = Arc::downgrade(&lease);
        d.destination = Some(lease);
        d.saving = true;
        cx.notify();
        let task = cx.background_spawn(async move {
            let initial = Path::new(&path)
                .parent()
                .and_then(Path::to_str)
                .unwrap_or("");
            let Some(folder) = folder_dialog::choose_for(initial, &roots, weak.clone())? else {
                return Ok(None);
            };
            let Some(_active) = weak.upgrade() else {
                return Ok(None);
            };
            previews::export::draft(&path, &folder, &content).map(Some)
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                let Some(d) = s.editor.as_mut() else { return };
                d.saving = false;
                d.destination = None;
                match result {
                    Ok(None) => {}
                    Err(message) => d.error = Some(message),
                    Ok(Some(path)) => {
                        d.confirm = false;
                        d.error = None;
                        d.exported = Some((text, path.to_string_lossy().into_owned()));
                    }
                }
                d.input.update(cx, |input, cx| input.focus(w, cx));
                cx.notify();
            });
        })
        .detach();
    }
    fn save_draft(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let Some(draft) = &mut self.editor else {
            return;
        };
        if draft.saving {
            return;
        }
        let text = draft.input.read(cx).value();
        if text == draft.baseline {
            self.cancel_edit(w, cx);
            return;
        }
        let Some(token) = self.page.edit_token.clone() else {
            return;
        };
        let Some(path) = self.row.as_ref().map(|r| r.path.clone()) else {
            return;
        };
        draft.saving = true;
        draft.confirm = false;
        draft.error = None;
        let content = text.to_string();
        let task = cx.background_spawn(async move { previews::save_text(&path, &token, &content) });
        cx.spawn_in(w,async move|this,cx|{
            let result=task.await;
            let _=this.update_in(cx,|s,w,cx|{
                let Some(d)=s.editor.as_mut() else {return};
                d.saving=false;
                match result{
                    Ok(())=>{
                        // An IME may commit its last composition after Save was pressed.
                        // Never clear any input that wasn't part of the submitted text.
                        if d.input.read(cx).value()!=text {
                            d.baseline=text;
                            d.error=Some(t("保存期间又输入了新内容。可另存 TXT 副本保留最新草稿。","Text changed while saving. Save a TXT copy to keep the latest edits.").into());
                            cx.notify();
                            return;
                        }
                        s.leave_editor(w,cx);
                        s.meta=None;
                        s.fetch(0,None,cx);
                    }
                    Err(e)=>{d.error=Some(e);d.input.update(cx,|i,cx|i.focus(w,cx));cx.notify();}
                }
            });
        }).detach();
        cx.notify();
    }
    pub(super) fn editor_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        match e.keystroke.key.as_str() {
            "s" if e.keystroke.modifiers.control
                && !e.keystroke.modifiers.alt
                && !e.keystroke.modifiers.platform =>
            {
                if !e.is_held {
                    if e.keystroke.modifiers.shift {
                        self.copy_draft(w, cx)
                    } else {
                        self.save_draft(w, cx)
                    }
                }
                cx.stop_propagation()
            }
            "escape" => {
                if !e.is_held {
                    self.cancel_edit(w, cx)
                }
                cx.stop_propagation()
            }
            _ => {}
        }
    }
    pub(super) fn editor_view(&self, p: Palette, cx: &Context<Self>) -> Div {
        let d = self.editor.as_ref().unwrap();
        let exported = d
            .exported
            .as_ref()
            .is_some_and(|(text, _)| d.input.read(cx).value() == *text);
        let cancel = if d.confirm {
            t("继续编辑", "Keep editing")
        } else if exported {
            t("完成", "Done")
        } else {
            t("取消", "Cancel")
        };
        let offer_copy = d.error.is_some() || (d.exported.is_some() && !exported);
        let save = if d.exported.is_some() {
            t("保存原文件", "Save original")
        } else {
            t("保存", "Save")
        };
        let mut bar = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .flex_none()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .text_size(px(13.));
        if d.confirm {
            bar = bar
                .child(
                    div()
                        .flex_1()
                        .text_color(p.danger)
                        .child(t("有未保存的更改。", "You have unsaved changes.")),
                )
                .child(
                    action("discard-text", t("放弃更改", "Discard changes"), p, false)
                        .text_color(p.danger)
                        .on_click(cx.listener(|s, _, w, cx| {
                            if s.editor.as_ref().is_some_and(|d| d.confirm && !d.saving) {
                                s.leave_editor(w, cx);
                                s.meta = None;
                                s.fetch(0, None, cx);
                            }
                        })),
                );
        } else {
            let save_key = keys::label(cx, Scope::Preview, "Ctrl+S");
            bar = bar.child(div().flex_1().min_w_0().truncate().text_color(p.dim).child(
                if save_key.is_empty() {
                    self.page.badge.clone()
                } else {
                    format!("{}   ·   {save_key}", self.page.badge)
                },
            ));
        }
        if d.saving {
            bar = bar.child(if d.destination.is_some() {
                t("正在另存副本…", "Saving a copy…")
            } else {
                t("正在保存…", "Saving…")
            });
        } else {
            bar = bar
                .child(
                    action("cancel-text", cancel, p, false)
                        .tooltip(crate::native_picker::view::fixed_hint(cancel, "Esc"))
                        .on_click(cx.listener(|s, _, w, cx| s.cancel_edit(w, cx))),
                )
                .child(
                    action(
                        "save-text-copy",
                        t("另存 TXT 副本", "Save TXT copy"),
                        p,
                        offer_copy,
                    )
                    .tooltip(crate::native_picker::view::hint_in(
                        Scope::Preview,
                        t(
                            "选择文件夹，另存 UTF-8 文本，重名时自动编号。",
                            "Choose a folder to save a UTF-8 copy. Existing names get a number.",
                        ),
                        "Ctrl+Shift+S",
                    ))
                    .on_click(cx.listener(|s, _, w, cx| s.copy_draft(w, cx))),
                )
                .child(
                    action("save-text", save, p, !offer_copy && !exported)
                        .tooltip(crate::native_picker::view::hint_in(
                            Scope::Preview,
                            save,
                            "Ctrl+S",
                        ))
                        .on_click(cx.listener(|s, _, w, cx| s.save_draft(w, cx))),
                );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar)
            .when_some(d.exported.as_ref(), |el, (_, path)| {
                let label = if exported {
                    t("副本已保存", "Copy saved")
                } else {
                    t("副本不含后续修改", "The copy excludes later edits")
                };
                el.child(
                    div()
                        .id("draft-copy-path")
                        .flex_none()
                        .px_3()
                        .py_2()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .gap_2()
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex_none()
                                .text_color(if exported { p.active } else { p.warning })
                                .child(label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(p.dim)
                                .child(path.clone()),
                        )
                        .tooltip(crate::native_picker::view::hint(path.clone(), "")),
                )
            })
            .when_some(d.error.clone(), |el, err| {
                el.child(
                    div()
                        .flex_none()
                        .px_3()
                        .py_2()
                        .text_size(px(13.))
                        .text_color(p.danger)
                        .child(err),
                )
            })
            .child(
                div().flex_1().min_h_0().min_w_0().p_2().child(
                    Textarea::new(&d.input)
                        .h(relative(1.))
                        .readonly(d.saving)
                        .bordered(false)
                        .aria_label(t("编辑文本", "Edit text")),
                ),
            )
    }
    pub(super) fn copy_source(&mut self, cx: &mut Context<Self>) {
        if self.copying || self.member.is_some() || !self.page.copy_source {
            return;
        }
        let Some(path) = self.row.as_ref().map(|r| r.path.clone()) else {
            return;
        };
        self.copying = true;
        self.copy_error = None;
        self.copied = false;
        let ticket = self.epoch.load(Ordering::Relaxed);
        let version = self.epoch.clone();
        let sequence = crate::files::clipboard_sequence();
        let op = cx.background_spawn(async move {
            previews::copy_text(&path, || {
                version.load(Ordering::Relaxed) == ticket
                    && sequence != 0
                    && crate::files::clipboard_sequence() == sequence
            })
        });
        cx.spawn(async move |this, cx| {
            let result = op.await;
            let _ = this.update(cx, |s, cx| {
                if s.epoch.load(Ordering::Relaxed) != ticket {
                    return;
                }
                s.copying = false;
                s.copied = result.is_ok();
                s.copy_error = result.err();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
