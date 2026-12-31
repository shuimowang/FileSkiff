//! A picker may suggest the active pane's file, never a selection from an
//! arbitrary tab. No clipboard, persistent selection history or idle polling.
use super::appearance::Palette;
use super::*;
use files::identity;
use std::os::windows::fs::MetadataExt;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SYSTEM, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

#[derive(Default)]
pub(super) struct State {
    offer: Option<Offer>,
    taken: bool,
    pub(super) formats: bool,
    pub(super) from_filter: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Origin {
    hwnd: String,
    tab: String,
    pane: String,
    split: bool,
    path: String,
}

fn active(state: &Value) -> Option<Origin> {
    if state["ready"] != true
        || state["visible"] != true
        || state["selectionCount"] != 1
        || state["truncated"] != false
        || !matches!(state["view"].as_str()?, "directory" | "search")
    {
        return None;
    }
    let [file] = state["selection"].as_array()?.as_slice() else {
        return None;
    };
    let tab = state["tabs"].get(state["activeTab"].as_u64()? as usize)?;
    let pane = state["activePane"].as_str()?;
    if tab["active"] != true
        || tab["id"] != state["activeTabId"]
        || tab["activePane"] != pane
        || !matches!(pane, "left" | "right")
        || tab["ready"] != true
        || tab["selection"] != state["selection"]
        || tab["view"] != state["view"]
    {
        return None;
    }
    Some(Origin {
        hwnd: state["hwnd"].as_str()?.into(),
        tab: tab["id"].as_str()?.into(),
        pane: pane.into(),
        split: tab["split"] == true,
        path: file.as_str()?.into(),
    })
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Offer {
    origin: Origin,
    id: identity::Identity,
    change: i64,
    bytes: u64,
    modified: u64,
}

impl Offer {
    fn read(roots: &[String], picker: &Picker, hidden: bool) -> Option<Self> {
        let origin = active(&crate::automation::current_selection(roots)?)?;
        let path = Path::new(&origin.path);
        if !data::in_scope(&origin.path, roots)
            || !picker.matches(&origin.path)
            || !identity::local(path)
            || path.file_name()?.to_str()?.trim().is_empty()
        {
            return None;
        }
        let handle = identity::open(
            path,
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
        .ok()?;
        let meta = handle.metadata().ok()?;
        let blocked = FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_SYSTEM
            | if hidden { 0 } else { FILE_ATTRIBUTE_HIDDEN };
        if !meta.is_file() || meta.file_attributes() & blocked != 0 {
            return None;
        }
        let id = identity::stable(&handle)?;
        Some(Self {
            origin,
            id,
            change: identity::change_time(&handle)?,
            bytes: meta.len(),
            modified: meta.last_write_time(),
        })
    }

    pub(super) fn verify(&self, picker: &Picker, roots: &[String], hidden: bool) -> bool {
        Self::read(roots, picker, hidden).as_ref() == Some(self)
    }
}

impl Browser {
    pub(super) fn suggest_selection(&self, cx: &mut Context<Self>) {
        if self.session.mode != Mode::File || !self.session.options.picker_selection {
            return;
        }
        let Some(picker) = self.session.picker.clone() else {
            return;
        };
        let roots = self.session.roots.clone();
        let hidden = self.session.show_hidden;
        let candidate = cx
            .background_executor()
            .spawn(async move { Offer::read(&roots, &picker, hidden) });
        cx.spawn(async move |this, cx| {
            if let Some(offer) = candidate.await {
                let _ = this.update(cx, |s, cx| {
                    s.chooser.offer = Some(offer);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn chosen_path(&self, input: &str) -> Option<&str> {
        let path = self.chooser.offer.as_ref()?.origin.path.as_str();
        (self.typed && self.chooser.taken && input == path).then_some(path)
    }

    pub(super) fn chosen_for_submission(&self, args: &Value) -> Option<Offer> {
        let [file] = args["paths"].as_array()?.as_slice() else {
            return None;
        };
        self.chosen_path(file.as_str()?)?;
        self.chooser.offer.clone()
    }

    pub(super) fn dismiss_choice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.chosen_path(&self.name.read(cx).value()).is_some() {
            self.clear_selection(w, cx);
        }
        self.chooser.offer = None;
        self.chooser.taken = false;
        cx.notify();
    }

    fn take_choice(&mut self, confirm: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.saving || self.address.checking() || self.picker_selected_count() > 1 {
            return;
        }
        let Some(offer) = &self.chooser.offer else {
            return;
        };
        let path = offer.origin.path.clone();
        self.user_selection(cx);
        self.reset_row_focus();
        self.session.reveal.clear();
        self.restore_position = None;
        self.error.clear();
        self.name_parent = None;
        self.chooser.taken = true;
        self.typed = true;
        self.name.update(cx, |f, cx| f.set_value(path, w, cx));
        self.focus.focus(w, cx);
        cx.notify();
        if confirm {
            self.accept(w, cx);
        }
    }

    pub(super) fn choice_row(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let offer = self.chooser.offer.as_ref()?;
        let locked = self.picker_selected_count() > 1;
        let path = Path::new(&offer.origin.path);
        let name = path.file_name()?.to_str()?.to_owned();
        let folder = path.parent()?.to_str()?.to_owned();
        let selected = self.chosen_path(&self.name.read(cx).value()).is_some();
        let title = t("青屿已选", "FileSkiff selection");
        let side = if !offer.origin.split {
            ""
        } else if offer.origin.pane == "right" {
            t("右栏", "Right pane")
        } else {
            t("左栏", "Left pane")
        };
        let help = if locked {
            t("请先清除多选。", "Clear the multiple selection first.")
        } else {
            t("单击填入，双击打开", "Click to fill, double-click to open")
        };
        let full = format!("{}\n{help}", offer.origin.path);
        let hide = t("本次隐藏", "Hide for this dialog");
        Some(
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .px_3()
                .gap_1()
                .border_b_1()
                .border_color(p.divider)
                .bg(if selected { p.selected } else { p.panel })
                .h(px(38.))
                .child(
                    div()
                        .id("use-current-selection")
                        .role(Role::Button)
                        .aria_label(format!("{title} {side} {name} {help}"))
                        .flex()
                        .items_center()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .gap_3()
                        .h(px(30.))
                        .rounded_md()
                        .when(!locked, |b| b.cursor_pointer().hover(move |d| d.bg(p.over)))
                        .when(locked, |b| b.opacity(0.55))
                        .tooltip(view::hint_in(
                            keys::Scope::Picker,
                            full,
                            if locked { "" } else { "F8" },
                        ))
                        .child(
                            view::glyph(if selected { "\u{e73e}" } else { "\u{e8a5}" })
                                .text_color(p.active),
                        )
                        .child(div().flex_shrink_0().text_color(p.active).child(title))
                        .when(!side.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(p.dim)
                                    .child(side),
                            )
                        })
                        .child(
                            div()
                                .max_w(relative(0.43))
                                .min_w_0()
                                .truncate()
                                .text_ellipsis_middle()
                                .font_weight(FontWeight::MEDIUM)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(p.dim)
                                .flex_shrink_0()
                                .child(view::bytes(offer.bytes)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_ellipsis_middle()
                                .text_size(px(12.))
                                .text_color(p.dim)
                                .child(folder),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(p.active)
                                .child(if selected {
                                    t("已填入", "Filled")
                                } else {
                                    t("填入", "Use file")
                                }),
                        )
                        .when(!locked, |b| {
                            b.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(p.dim)
                                    .child(keys::label(cx, keys::Scope::Picker, "F8")),
                            )
                        })
                        .on_click(cx.listener(|s, e: &ClickEvent, w, cx| {
                            s.take_choice(e.click_count() == 2, w, cx)
                        })),
                )
                .child(
                    view::icon_button("hide-current-selection", "\u{e711}", p)
                        .role(Role::Button)
                        .aria_label(hide)
                        .tooltip(view::fixed_hint(hide, ""))
                        .on_click(cx.listener(|s, _, w, cx| {
                            if !s.saving {
                                s.dismiss_choice(w, cx)
                            }
                        })),
                ),
        )
    }
}

impl Browser {
    pub(super) fn picker_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if e.keystroke.modifiers.modified() {
            return false;
        }
        match e.keystroke.key.as_str() {
            "f8" if self.chooser.offer.is_some() => {
                if !e.is_held && !self.picker_composing(cx) {
                    self.take_choice(false, w, cx);
                }
            }
            "f12" if self.session.recipient.is_some() => {
                if !e.is_held
                    && !self.saving
                    && !self.session.picker().closing()
                    && !self.picker_composing(cx)
                {
                    self.session.picker().return_to_system();
                }
            }
            "f11" if self.session.recipient.is_some() => {
                if !e.is_held && !self.picker_composing(cx) {
                    self.handoff_here(cx);
                }
            }
            "escape" if self.chooser.formats => {
                self.chooser.formats = false;
                cx.notify();
            }
            "escape"
                if self.chooser.from_filter
                    && self.source == "search"
                    && !self.location.read(cx).focus_handle(cx).is_focused(w)
                    && !self.address.travelling()
                    && !self.back.is_empty() =>
            {
                self.history(true, w, cx);
            }
            _ => return false,
        }
        true
    }

    // Only carry a real folder. A virtual list without a single concrete
    // selection has no unambiguous destination. F12 always preserves the host.
    pub(super) fn handoff_target(&self, cx: &App) -> Option<(String, Option<String>)> {
        if self.session.recipient.is_none()
            || self.saving
            || self.address.checking()
            || self.creating
            || self.overwrite.is_some()
            || self.session.picker().closing()
        {
            return None;
        }
        let picker = self.session.picker.as_ref()?;
        let mut folder = self.session.path.clone();
        let mut name = None;
        if self.session.mode == Mode::Save
            && self.active_dir().is_none()
            && !self.name.read(cx).value().is_empty()
        {
            let paths = self.typed_paths(cx).ok()?;
            let [path] = paths.as_slice() else {
                return None;
            };
            let file = Path::new(path);
            folder = file.parent()?.to_str()?.to_owned();
            let mut leaf = file.file_name()?.to_str()?.to_owned();
            if let Some(ext) = picker.save_suffix(file) {
                leaf.push_str(ext);
            }
            files::child_path(Path::new(&folder), &leaf).ok()?;
            if !picker.matches(&leaf) {
                return None;
            }
            name = Some(leaf);
        } else if self.chosen_path(&self.name.read(cx).value()).is_some() || !self.source.is_empty()
        {
            let args = self.candidate(cx).ok()?;
            let [item] = args["paths"].as_array()?.as_slice() else {
                return None;
            };
            let path = Path::new(item.as_str()?);
            let dir = if self.session.mode == Mode::Folder || self.active_dir().is_some() {
                path
            } else {
                path.parent()?
            };
            folder = dir.to_str()?.to_owned();
        }
        if folder.as_bytes().get(1) != Some(&b':')
            || folder.matches('%').count() > 1
            || name.as_ref().is_some_and(|n| n.trim() != n)
        {
            return None;
        }
        data::in_scope(&folder, &self.session.roots).then_some((folder, name))
    }

    pub(super) fn handoff_here(&self, cx: &App) {
        if let Some((folder, name)) = self.handoff_target(cx) {
            self.session
                .picker()
                .continue_here(&folder, name.as_deref());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::active;
    use serde_json::json;
    #[test]
    fn only_the_active_single_selection_can_be_offered() {
        let path = r"D:\other\chosen.zip";
        let mut state = json!({"hwnd":"42","activeTab":0,"activeTabId":"x","activePane":"right",
            "visible":true,"view":"directory","ready":true,"selectionCount":1,"selection":[path],"truncated":false,
            "tabs":[{"id":"x","ready":true,"view":"directory","active":true,"split":true,
                "activePane":"right","selection":[path],"panes":{"left":{"selection":["C:\\chosen.zip"]}}}]});
        let origin = active(&state).unwrap();
        assert!(origin.split && origin.pane == "right" && origin.path == path);
        for (k, v) in [
            ("activeTab", json!(1)),
            ("activePane", json!("left")),
            ("selectionCount", json!(2)),
            ("ready", json!(false)),
            ("view", json!("shelf")),
            ("truncated", json!(true)),
            ("visible", json!(false)),
        ] {
            let mut changed = state.clone();
            changed[k] = v;
            assert!(active(&changed).is_none(), "{k}");
        }
        state["selection"] = json!([path, path]);
        assert!(active(&state).is_none());
    }
}
