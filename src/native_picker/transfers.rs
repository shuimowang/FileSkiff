//! Drag payloads are assembled once, at drag start, not once per visible row.
use super::drag_out::{Gesture, Source};
use super::*;
use std::{cell::OnceCell, rc::Rc};

pub(super) struct Snapshot {
    generation: u64,
    items: Vec<(String, bool)>,
}

struct Files {
    source: WeakEntity<Browser>,
    generation: u64,
    at: usize,
    path: String,
    snapshot: OnceCell<Rc<Gesture<Browser>>>,
    hint: OnceCell<WeakEntity<DragLabel>>,
}

struct DragLabel {
    label: String,
    shelf: bool,
}
impl Render for DragLabel {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let verb = if self.shelf {
            t("加入暂存", "Add to shelf")
        } else if window.modifiers().shift {
            t("移动", "Move")
        } else {
            t("复制", "Copy")
        };
        div().pl(px(15.)).pt(px(12.)).child(
            div()
                .bg(rgb(0x126f65))
                .text_color(rgb(0xffffff))
                .text_size(px(13.))
                .max_w(px(280.))
                .px_3()
                .py_2()
                .rounded_md()
                .shadow_md()
                .child(div().truncate().child(format!("{verb}  ·  {}", self.label))),
        )
    }
}

fn same_parent(paths: &[(String, bool)], dest: &str) -> bool {
    let dest = files::path_key(Path::new(dest));
    paths.iter().all(|(path, _)| {
        Path::new(path)
            .parent()
            .is_some_and(|p| files::path_key(p) == dest)
    })
}
impl Files {
    fn unchanged(&self, src: &Browser) -> bool {
        self.snapshot
            .get()
            .is_some_and(|gesture| src.valid(&gesture.data))
    }
}
impl Source for Browser {
    type Snapshot = Snapshot;
    fn valid(&self, snap: &Snapshot) -> bool {
        self.generation == snap.generation
            && !self.busy
            && !self.ops.active()
            && !self.ops.modal()
            && !self.creating
            && !snap.items.is_empty()
            && snap.items.len() == self.selected.len()
            && snap
                .items
                .iter()
                .zip(&self.selected)
                .all(|((p, d), index)| {
                    self.rows
                        .get(*index)
                        .is_some_and(|r| r.path == *p && r.dir == *d)
                })
    }
    fn paths(&self, snap: &Snapshot) -> Vec<String> {
        snap.items.iter().map(|(p, _)| p.clone()).collect()
    }
    fn ticket(&self) -> Option<Value> {
        self.is_shelf_panel().then(|| self.shelf_request())
    }
    fn failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.notify_operation(message, true, cx)
    }
}
impl Browser {
    pub(super) fn row(
        &self,
        element: Stateful<Div>,
        pos: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.session.mode != Mode::Browse || self.busy || self.ops.active() || self.creating {
            return element;
        }
        let Some(row) = self.shown.get(pos).and_then(|i| self.rows.get(*i)) else {
            return element;
        };
        let drag = Files {
            source: cx.weak_entity(),
            generation: self.generation,
            at: pos,
            path: row.path.clone(),
            snapshot: OnceCell::new(),
            hint: OnceCell::new(),
        };
        let element = element
            .on_drag(drag, |drag, _, window, cx| {
                let label = drag
                    .source
                    .update(cx, |src, cx| {
                        if src.generation != drag.generation
                            || src.busy
                            || src.ops.active()
                            || src.creating
                            || src.ops.modal()
                        {
                            return String::new();
                        }
                        let Some(&index) = src.shown.get(drag.at) else {
                            return String::new();
                        };
                        if src.rows[index].path != drag.path {
                            return String::new();
                        }
                        if !src.selected.contains(&index) {
                            src.select(drag.at, false, false, window, cx);
                        }
                        let items = drag.snapshot.get_or_init(|| {
                            let items = src
                                .selected
                                .iter()
                                .map(|i| (src.rows[*i].path.clone(), src.rows[*i].dir))
                                .collect();
                            Gesture::new(
                                Snapshot {
                                    generation: drag.generation,
                                    items,
                                },
                                drag.source.clone(),
                                window,
                                cx,
                            )
                        });
                        if items.data.items.len() > 1 {
                            format!("{} {}", items.data.items.len(), t("项", "items"))
                        } else {
                            src.rows[index].name.clone()
                        }
                    })
                    .unwrap_or_default();
                let ghost = cx.new(|_| DragLabel {
                    label,
                    shelf: false,
                });
                let _ = drag.hint.set(ghost.downgrade());
                ghost
            })
            .external_drag_payload(|drag: &Files, _, cx| {
                if !drag
                    .source
                    .read_with(cx, |src, _| src.source != "shelf" && drag.unchanged(src))
                    .unwrap_or(false)
                {
                    return None;
                }
                let entries = drag
                    .snapshot
                    .get()?
                    .data
                    .items
                    .iter()
                    .map(|(path, dir)| (PathBuf::from(path), *dir));
                Some(ExternalDragPayload::Files(FileDragPaths::new(entries)))
            });
        if row.dir && !self.is_shelf_panel() {
            self.drop_area(element, Some(row.path.clone()), cx)
        } else {
            element
        }
    }

    pub(super) fn drop_area(
        &self,
        element: Stateful<Div>,
        dest: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.session.mode != Mode::Browse
            || self.ops.active()
            || self.ops.modal()
            || self.creating
            || self.busy
        {
            return element;
        }
        let element = if dest.is_none() {
            element.on_drag_move(cx.listener(Self::start_export))
        } else {
            element
        };
        if dest.is_none() && self.is_shelf_panel() {
            let p = view::Palette::new(self.session.dark);
            let receiver = cx.weak_entity();
            return element
                .drag_over::<Files>(move |s, _, _, _| s.border_2().border_color(p.active))
                .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_2().border_color(p.active))
                .on_drop(move |drag: &Files, w, cx| {
                    cx.stop_propagation();
                    if drag.source == receiver || !drag_out::can_drop_here(w) {
                        return;
                    }
                    if let Ok(Some(paths)) = drag.source.read_with(cx, |src, _| {
                        drag.unchanged(src).then(|| src.operation_paths())
                    }) {
                        let _ = receiver.update(cx, |s, cx| s.add_to_shelf(paths, cx));
                    }
                })
                .on_drop(cx.listener(move |s, paths: &ExternalPaths, w, cx| {
                    cx.stop_propagation();
                    if drag_out::self_drop(w) {
                        return;
                    }
                    if let Some(paths) = paths
                        .paths()
                        .iter()
                        .map(|p| p.to_str().map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                    {
                        s.add_to_shelf(paths, cx);
                    }
                }));
        }
        if dest.is_none() && !self.source.is_empty() {
            return element;
        }
        let row_target = dest.is_some();
        let target = dest.unwrap_or_else(|| self.session.path.clone());
        let receiver = cx.weak_entity();
        let generation = self.generation;
        let copy_to = target.clone();
        let color = view::Palette::new(self.session.dark);
        let decorate = move |style: StyleRefinement| {
            if row_target {
                style.bg(color.soft).text_color(color.active)
            } else {
                style.bg(color.over)
            }
        };
        element
            .drag_over::<Files>(move |s, _, _, _| decorate(s))
            .drag_over::<ExternalPaths>(move |s, _, _, _| decorate(s))
            .on_drop(move |drag: &Files, w, cx| {
                cx.stop_propagation();
                if !receiver
                    .read_with(cx, |r, _| {
                        r.generation == generation
                            && !r.busy
                            && !r.ops.active()
                            && !r.ops.modal()
                            && !r.creating
                    })
                    .unwrap_or(false)
                {
                    return;
                }
                let moving = w.modifiers().shift;
                let _ = drag.source.update(cx, |src, cx| {
                    if !drag.unchanged(src) {
                        return;
                    }
                    let Some(gesture) = drag.snapshot.get().filter(|_| drag_out::can_drop_here(w))
                    else {
                        return;
                    };
                    let items = &gesture.data.items;
                    // A drag that ends back in this directory must not create duplicates.
                    if same_parent(items, &target) || items.iter().any(|(p, _)| p == &target) {
                        return;
                    }
                    src.transfer_to(target.clone(), moving, w, cx);
                });
            })
            .on_drop(cx.listener(move |dst, paths: &ExternalPaths, w, cx| {
                cx.stop_propagation();
                if dst.generation != generation || dst.busy || drag_out::self_drop(w) {
                    return;
                }
                let Some(paths) = paths
                    .paths()
                    .iter()
                    .map(|p| p.to_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                else {
                    return;
                };
                dst.import_paths(paths, copy_to.clone(), w, cx);
            }))
    }
}

impl Browser {
    fn start_export(
        &mut self,
        event: &DragMoveEvent<Files>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let Some(drag) = event.dragged_item().downcast_ref::<Files>() else {
            return;
        };
        if drag.source == cx.weak_entity() {
            if let Some(gesture) = drag.snapshot.get() {
                gesture.check(self, event.event.position, w, cx);
            }
        } else if self.is_shelf_panel()
            && let Some(hint) = drag.hint.get()
        {
            let over = event.bounds.contains(&event.event.position);
            let _ = hint.update(cx, |ghost, cx| {
                if ghost.shelf != over {
                    ghost.shelf = over;
                    cx.notify();
                }
            });
        }
    }
}
#[cfg(test)]
mod tests {
    use super::same_parent;
    #[test]
    fn dropping_back_in_source_is_a_noop_but_not_a_mixed_selection() {
        let mut files = vec![
            (r"C:\工作\A.txt".to_string(), false),
            (r"C:\工作\B".to_string(), true),
        ];
        assert!(same_parent(&files, r"c:\工作"));
        files.push((r"D:\Other\foo.zip".to_string(), false));
        assert!(!same_parent(&files, r"c:\工作"));
    }
}
