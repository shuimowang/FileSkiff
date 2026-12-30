//! An opt-in batch belongs to exactly one multi-file picker. Only an explicit
//! add or a file drop survives navigation. No writes to the global shelf.
use super::appearance::Palette;
use super::*;
use crate::shelf::PickerFile;
use std::collections::{HashSet, VecDeque};

type Items = Arc<Vec<Arc<PickerFile>>>;
const LIMIT: usize = 20_000;
#[derive(Default)]
pub(super) struct State {
    entries: Items,
    undo: VecDeque<Items>,
    expanded: bool,
    dropped: Option<String>,
    previous_sort: Option<(Sort, bool)>,
}

impl State {
    pub(super) fn literal(&self, input: &str) -> Option<&str> {
        self.dropped.as_deref().filter(|s| *s == input)
    }
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(super) fn review_failed_submission(&mut self) {
        self.expanded = self.len() > 0;
    }
    pub(super) fn snapshot(&self) -> Items {
        self.entries.clone()
    }
    fn replace(&mut self, entries: Items) {
        if self.undo.len() >= 12 {
            self.undo.pop_front();
        }
        self.undo
            .push_back(std::mem::replace(&mut self.entries, entries));
        self.expanded &= self.len() != 0;
    }
    fn undo(&mut self) {
        if let Some(before) = self.undo.pop_back() {
            self.entries = before;
            self.expanded = self.len() > 0;
        }
    }
    fn remove(&mut self, index: usize) {
        if index < self.len() {
            let mut new = self.entries.as_ref().clone();
            new.remove(index);
            self.replace(Arc::new(new));
        }
    }
}

fn merge(existing: &Items, paths: &[String]) -> Result<Items, String> {
    let mut ids: HashSet<_> = existing.iter().map(|file| file.key()).collect();
    let mut next = existing.as_ref().clone();
    for path in paths {
        let file = PickerFile::capture(path)?;
        if ids.insert(file.key()) {
            if next.len() >= LIMIT {
                return Err(t(
                    "操作超过 20,000 个项目。",
                    "This operation exceeds 20,000 items.",
                )
                .into());
            }
            next.push(Arc::new(file));
        }
    }
    Ok(Arc::new(next))
}

// Check the shelf ticket at import time. Once added, these are independent
// file references. Clearing the shelf cannot delete or retarget this batch.
fn collect(existing: &Items, picker: &Picker, args: &Value) -> Result<Items, String> {
    let requested = crate::strings(args, "paths")?;
    if requested.is_empty() {
        return Ok(existing.clone());
    }
    let _guard = crate::shelf::hold(args, &requested)?;
    for path in &requested {
        if !picker.matches(path) {
            return Err(t(
                "文件类型不符合当前筛选条件。",
                "The file type does not match the current filter.",
            )
            .into());
        }
    }
    merge(existing, &requested)
}

pub(super) fn submit(existing: &Items, picker: &Picker, args: &Value) -> Result<Value, String> {
    let entries = collect(existing, picker, args)?;
    let mut paths = Vec::with_capacity(entries.len());
    for item in entries.iter() {
        item.verify()
            .map_err(|detail| format!("{} · {}", detail, item.entry().path))?;
        paths.push(&item.entry().path);
    }
    picker.submit(&json!({"paths":paths}))
}

impl Browser {
    pub(super) fn enter_picker_source(&mut self, source: &str) {
        if self.session.mode != Mode::File || self.source == source {
            return;
        }
        if source == "downloads" {
            self.batch.previous_sort = Some((self.sort, self.reverse));
            self.sort = Sort::Time;
            self.reverse = true;
        } else if self.source == "downloads" {
            (self.sort, self.reverse) = self
                .batch
                .previous_sort
                .take()
                .unwrap_or((Sort::Name, false));
        }
    }

    pub(super) fn pick_dropped_paths(
        &mut self,
        paths: Vec<String>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty()
            || self.session.mode != Mode::File
            || self.saving
            || self.creating
            || self.address.checking()
        {
            return;
        }
        if self.multiple_files() {
            self.add_batch(Some(paths), w, cx);
        } else if let [path] = paths.as_slice() {
            self.user_selection(cx);
            self.reset_row_focus();
            self.name_parent = None;
            self.session.reveal.clear();
            self.restore_position = None;
            self.batch.dropped = Some(path.clone());
            self.typed = true;
            self.error.clear();
            self.name
                .update(cx, |f, cx| f.set_value(path.clone(), w, cx));
            self.focus.focus(w, cx);
            cx.notify();
        }
    }

    fn add_batch(&mut self, drop: Option<Vec<String>>, w: &mut Window, cx: &mut Context<Self>) {
        if !self.multiple_files() || self.saving || self.address.checking() || self.creating {
            return;
        }
        let external = drop.is_some();
        let args = if let Some(paths) = drop {
            json!({"paths":paths})
        } else {
            if self.active_dir().is_some() {
                return;
            }
            match self.candidate(cx) {
                Ok(v) => v,
                Err(message) => {
                    self.error = message;
                    cx.notify();
                    return;
                }
            }
        };
        if args["paths"][0].as_str().is_none_or(str::is_empty) {
            return;
        }
        let Some(picker) = self.session.picker.clone() else {
            return;
        };
        let expected = (!external).then(|| args.clone());
        let chosen = self.chosen_for_submission(&args);
        let hidden = self.session.show_hidden;
        let roots = self.session.roots.clone();
        let items = self.batch.snapshot();
        let revision = self.generation;
        self.saving = true;
        self.error.clear();
        cx.notify();
        let pending = cx.background_executor().spawn(async move {
            if chosen.is_some_and(|offer| !offer.verify(&picker, &roots, hidden)) {
                return Err(t(
                    "主窗口选区或文件已变化，请重新选择。",
                    "The selection or file changed. Select it again.",
                )
                .to_owned());
            }
            collect(&items, &picker, &args)
        });
        cx.spawn_in(w, async move |this, cx| {
            let outcome = pending.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.saving = false;
                if revision == s.generation
                    && expected
                        .as_ref()
                        .is_none_or(|v| s.candidate(cx).as_ref() == Ok(v))
                {
                    match outcome {
                        Ok(next) => {
                            if next.len() != s.batch.len() {
                                s.batch.replace(next);
                            } else {
                                s.batch.expanded = true;
                            }
                            s.user_selection(cx);
                            s.clear_selection(w, cx);
                            s.focus.focus(w, cx);
                        }
                        Err(message) => s.error = message,
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn edit_batch(&mut self, op: impl FnOnce(&mut State), w: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        op(&mut self.batch);
        self.error.clear();
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(super) fn basket_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.multiple_files() || self.picker_composing(cx) {
            return false;
        }
        let m = e.keystroke.modifiers;
        let key = e.keystroke.key.as_str();
        if m.alt && !m.control && !m.shift && !m.platform && key == "a" {
            if !e.is_held {
                self.add_batch(None, w, cx);
            }
        } else if m.alt
            && !m.control
            && !m.shift
            && !m.platform
            && key == "b"
            && self.batch.len() > 0
        {
            if !e.is_held {
                self.batch.expanded = !self.batch.expanded;
                cx.notify();
            }
        } else if m.control
            && !m.alt
            && !m.shift
            && !m.platform
            && key == "z"
            && self.focus.is_focused(w)
            && !self.batch.undo.is_empty()
        {
            if !e.is_held {
                self.edit_batch(State::undo, w, cx);
            }
        } else if key == "escape"
            && self.batch.expanded
            && self.focus.is_focused(w)
            && !self.chooser.formats
        {
            self.batch.expanded = false;
            cx.notify();
        } else {
            return false;
        }
        true
    }

    pub(super) fn batch_bar(&self, can_add: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let n = self.batch.len();
        let open = self.batch.expanded;
        let review = t("查看本次已选", "Review this selection");
        let add = t("加入本次", "Add files");
        let caption = crate::i18n::fmt!("本次已选 {n}","Selected {n}";n);
        let reset = t("清空清单", "Clear selection list");
        let undo = t("撤销", "Undo");
        let more = t(
            "换目录后保留，关闭窗口即清除。",
            "Kept across folders until this dialog closes.",
        );
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .h(px(28.))
            .flex_shrink_0()
            .child(
                div()
                    .id("batch-review")
                    .role(Role::Button)
                    .aria_label(review)
                    .aria_expanded(open)
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(28.))
                    .text_color(if n > 0 { p.active } else { p.dim })
                    .tooltip(view::hint_in(keys::Scope::Picker, review, "Alt+B"))
                    .child(
                        view::glyph(if open { "\u{e70d}" } else { "\u{e70e}" }).text_size(px(11.)),
                    )
                    .child(caption)
                    .when(n > 0, |b| {
                        b.cursor_pointer().on_click(cx.listener(|s, _, w, cx| {
                            s.batch.expanded = !s.batch.expanded;
                            s.focus.focus(w, cx);
                            cx.notify();
                        }))
                    }),
            )
            .child(
                view::action("batch-add", add, p, false)
                    .h(px(27.))
                    .px_2()
                    .gap_1()
                    .tooltip(view::hint_in(
                        keys::Scope::Picker,
                        t("加入本次已选", "Add to this selection"),
                        "Alt+A",
                    ))
                    .child(div().text_size(px(11.)).child(keys::label(
                        cx,
                        keys::Scope::Picker,
                        "Alt+A",
                    )))
                    .when(!can_add, |b| b.opacity(0.55))
                    .when(can_add, |b| {
                        b.cursor_pointer()
                            .on_click(cx.listener(|s, _, w, cx| s.add_batch(None, w, cx)))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .child(more),
            )
            .when(!self.batch.undo.is_empty(), |b| {
                b.child(
                    view::icon_button("batch-undo", "\u{e7a7}", p)
                        .role(Role::Button)
                        .aria_label(undo)
                        .tooltip(view::fixed_hint(undo, "Ctrl+Z"))
                        .on_click(cx.listener(|s, _, w, cx| s.edit_batch(State::undo, w, cx))),
                )
            })
            .when(n > 0, |b| {
                b.child(
                    view::action("batch-clear", reset, p, false)
                        .h(px(27.))
                        .px_2()
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.edit_batch(|state| state.replace(Arc::default()), w, cx)
                        })),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(bar)
            .when(open && n > 0, |d| {
                d.child(
                    uniform_list(
                        "batch-contents",
                        n,
                        cx.processor(|s, range: std::ops::Range<usize>, _, cx| {
                            let p = Palette::new(s.session.dark);
                            range
                                .filter_map(|i| {
                                    let entry = s.batch.entries.get(i)?.entry();
                                    let locate = t("打开所在位置", "Open file location");
                                    let remove = t("从本次移除", "Remove from selection");
                                    let path = entry.path.clone();
                                    let folder = Path::new(&path).parent()?.display().to_string();
                                    let full = path.clone();
                                    Some(
                                        div()
                                            .id(("batch-item", i))
                                            .w_full()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .px_2()
                                            .h(px(30.))
                                            .rounded_sm()
                                            .hover(move |b| b.bg(p.over))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .max_w(relative(0.45))
                                                    .truncate()
                                                    .text_ellipsis_middle()
                                                    .child(entry.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_ellipsis_middle()
                                                    .text_color(p.dim)
                                                    .text_size(px(12.))
                                                    .child(folder.clone()),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .text_color(p.dim)
                                                    .text_size(px(12.))
                                                    .child(view::bytes(
                                                        entry.size.unwrap_or_default(),
                                                    )),
                                            )
                                            .tooltip(view::fixed_hint(full, ""))
                                            .child(
                                                view::icon_button("batch-locate", "\u{e838}", p)
                                                    .role(Role::Button)
                                                    .aria_label(locate)
                                                    .tooltip(view::fixed_hint(locate, ""))
                                                    .on_click(cx.listener(move |s, _, w, cx| {
                                                        if !s.saving {
                                                            s.batch.expanded = false;
                                                            s.go_and_select(
                                                                folder.clone(),
                                                                Some(path.clone()),
                                                                w,
                                                                cx,
                                                            );
                                                        }
                                                    })),
                                            )
                                            .child(
                                                view::icon_button("batch-remove", "\u{e711}", p)
                                                    .role(Role::Button)
                                                    .aria_label(remove)
                                                    .tooltip(view::fixed_hint(remove, ""))
                                                    .on_click(cx.listener(move |s, _, w, cx| {
                                                        s.edit_batch(|b| b.remove(i), w, cx)
                                                    })),
                                            ),
                                    )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .w_full()
                    .h(px(n.min(4) as f32 * 30.))
                    .bg(p.panel)
                    .rounded_md(),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{Items, State, merge};
    use std::fs;

    #[test]
    fn basket_deduplicates_identity_but_not_equal_names_and_undo_is_local() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("same.zip");
        let b = temp.path().join("other/same.zip");
        fs::create_dir(b.parent().unwrap()).unwrap();
        fs::write(&a, "first").unwrap();
        fs::write(&b, "second").unwrap();
        let alias = temp.path().join("alias.zip");
        fs::hard_link(&a, &alias).unwrap();
        let handle = crate::files::identity::open(&a, 0, 7).unwrap();
        assert!(crate::files::identity::stable(&handle).is_none());
        assert!(crate::files::identity::picker_id(&handle).is_some());
        let items = merge(
            &Items::default(),
            &[a, b, alias].map(|p| p.display().to_string()),
        )
        .unwrap();
        let mut state = State::default();
        state.replace(items);
        assert_eq!(state.len(), 2);
        state.remove(0);
        assert_eq!(state.len(), 1);
        state.replace(Items::default());
        assert_eq!(state.len(), 0);
        state.undo();
        assert_eq!(state.len(), 1);
        state.undo();
        assert_eq!(state.len(), 2);
        state.undo();
        assert_eq!(state.len(), 0);
    }
    #[test]
    fn stale_items_and_failed_imports_are_not_silently_submitted() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("choice.txt");
        fs::write(&a, "first").unwrap();
        let path = a.display().to_string();
        let items = merge(&Items::default(), std::slice::from_ref(&path)).unwrap();
        fs::rename(&a, temp.path().join("old")).unwrap();
        fs::write(&a, "other").unwrap();
        assert!(items[0].verify().is_err());
        assert!(merge(&items, &[path, "not a file".to_owned()]).is_err());
        assert_eq!(items.len(), 1);
    }
}
