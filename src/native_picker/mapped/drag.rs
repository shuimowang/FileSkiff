//! Drag gestures are bound to paths and item versions, never to the current
//! selection after a tab switch. The file-operation queue owns the actual I/O.
use super::super::drag_out::{Gesture, Source};
use super::{Board, Item};
use crate::{files, i18n::t};
use gpui::{prelude::*, *};
use std::rc::Rc;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[derive(Default)]
pub(super) struct State {
    hover: Option<(String, Task<()>)>,
    outgoing: Option<Arc<Selection>>,
}

#[derive(PartialEq, Clone, Copy)]
struct Stamp {
    dir: bool,
    size: u64,
    modified: i64,
    attrs: u32,
}
impl From<&Item> for Stamp {
    fn from(i: &Item) -> Self {
        Self {
            dir: i.dir,
            size: i.size,
            modified: i.modified,
            attrs: i.attrs,
        }
    }
}

pub(super) struct Selection {
    group: String,
    items: BTreeMap<String, Stamp>,
}
impl Selection {
    fn unchanged(&self, board: &Board) -> bool {
        let Some(src) = board.groups.iter().find(|g| g.id == self.group) else {
            return false;
        };
        let mut found = 0;
        for item in &src.items {
            if let Some(stamp) = self.items.get(&item.path) {
                if Stamp::from(item) != *stamp {
                    return false;
                }
                found += 1;
            }
        }
        found > 0 && found == self.items.len()
    }
}
struct Payload {
    group: String,
    path: String,
    origin: WeakEntity<Board>,
    snapshot: OnceCell<Rc<Gesture<Board>>>,
}
struct Label(String);
impl Render for Label {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let verb = if w.modifiers().shift {
            t("移动", "Move")
        } else {
            t("复制", "Copy")
        };
        div().pl(px(15.)).pt(px(12.)).when(!self.0.is_empty(), |d| {
            d.child(
                div()
                    .bg(rgb(0x126f65))
                    .text_color(rgb(0xffffff))
                    .max_w(px(280.))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .shadow_md()
                    .text_size(px(13.))
                    .child(div().truncate().child(format!("{verb}  ·  {}", self.0))),
            )
        })
    }
}

fn within(path: &Path, roots: &[String]) -> bool {
    path.is_absolute()
        && !path.components().any(|p| matches!(p, Component::ParentDir))
        && (roots.is_empty()
            || roots.iter().any(|root| {
                let root = files::path_key(Path::new(root));
                !root.is_empty() && Path::new(&files::path_key(path)).starts_with(&root)
            }))
}

// Never issue a same-parent copy or accidentally turn a drop on the source
// into a copy of a directory inside itself. The transfer backend also checks
// resolved parents and directory junctions before writing anything.
fn prepare_drop(paths: Vec<String>, target: &str, roots: &[String]) -> Option<Vec<String>> {
    let dest = Path::new(target);
    if !within(dest, roots) || paths.is_empty() || paths.len() > 20_000 {
        return None;
    }
    let destination = files::path_key(dest);
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for input in paths {
        let path = Path::new(&input);
        if !within(path, roots) {
            return None;
        }
        let key = files::path_key(path);
        if Path::new(&destination).starts_with(&key) {
            return None;
        }
        if files::path_key(path.parent()?) != destination && seen.insert(key) {
            result.push(input);
        }
    }
    Some(result)
}

fn stale() -> String {
    t(
        "项目或所在目录已变化，已停止操作。",
        "The item or its folder changed. No action taken.",
    )
    .to_owned()
}
#[derive(Clone)]
struct Destination {
    group: String,
    parent: String,
    child: Option<String>,
    tab: bool,
}
impl Destination {
    fn resolve(&self, board: &Board) -> Option<String> {
        let (index, group) = board
            .groups
            .iter()
            .enumerate()
            .find(|(_, g)| g.id == self.group)?;
        if group.path != self.parent || (!self.tab && index != board.active) {
            return None;
        }
        if let Some(child) = &self.child {
            group
                .items
                .iter()
                .any(|r| r.dir && r.path == *child)
                .then(|| child.clone())
        } else {
            Some(group.path.clone())
        }
    }
}
impl Board {
    // GPUI delivers drag-move notifications in the capture phase, including
    // over a modal overlay. A drag outside a preview must not change the
    // selected tab underneath that preview.
    fn accepts_drag(&self) -> bool {
        !self.starting
            && !self.adding
            && !self.tasks_open
            && self.preview.is_none()
            && self.menu.is_none()
            && !self.groups.is_empty()
    }

    pub(super) fn draggable(
        &self,
        d: Stateful<Div>,
        item: &Item,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let Some(group) = self.groups.get(self.active) else {
            return d;
        };
        let payload = Payload {
            origin: cx.weak_entity(),
            group: group.id.clone(),
            path: item.path.clone(),
            snapshot: OnceCell::new(),
        };
        let d = d
            .on_drag(payload, |drag, _, window, cx| {
                let label = drag
                    .origin
                    .update(cx, |s, cx| {
                        s.drag.hover = None;
                        if !s.accepts_drag()
                            || s.drag.outgoing.is_some()
                            || s.groups.get(s.active)?.id != drag.group
                        {
                            return None;
                        }
                        if !s.selected.contains(&drag.path) {
                            s.select_path(&drag.path, false, false, cx);
                        }
                        let group = s.groups.get(s.active)?;
                        let items: BTreeMap<_, _> = group
                            .items
                            .iter()
                            .filter(|item| s.selected.contains(&item.path))
                            .map(|item| (item.path.clone(), Stamp::from(item)))
                            .collect();
                        let n = items.len();
                        if n == 0
                            || n > 20_000
                            || n != s.selected.len()
                            || !items.contains_key(&drag.path)
                        {
                            return None;
                        }
                        let label = if n > 1 {
                            format!("{n} {}", t("项", "items"))
                        } else {
                            group
                                .items
                                .iter()
                                .find(|r| r.path == drag.path)?
                                .title
                                .clone()
                        };
                        let snap = Arc::new(Selection {
                            group: drag.group.clone(),
                            items,
                        });
                        let _ =
                            drag.snapshot
                                .set(Gesture::new(snap, drag.origin.clone(), window, cx));
                        Some(label)
                    })
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                cx.new(|_| Label(label))
            })
            .external_drag_payload(|drag: &Payload, _, cx| {
                let snap = &drag.snapshot.get()?.data;
                if !drag
                    .origin
                    .read_with(cx, |s, _| snap.unchanged(s))
                    .unwrap_or(false)
                {
                    return None;
                }
                let entries = snap
                    .items
                    .iter()
                    .map(|(path, stamp)| (PathBuf::from(path), stamp.dir));
                Some(ExternalDragPayload::Files(FileDragPaths::new(entries)))
            });
        if item.dir {
            self.bind_drop(
                d,
                Destination {
                    group: group.id.clone(),
                    parent: group.path.clone(),
                    child: Some(item.path.clone()),
                    tab: false,
                },
                cx,
            )
        } else {
            d
        }
    }
    pub(super) fn drop_body(&self, d: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let d = d.on_drag_move(cx.listener(Self::export));
        let Some(group) = self.groups.get(self.active) else {
            return d;
        };
        self.bind_drop(
            d,
            Destination {
                group: group.id.clone(),
                parent: group.path.clone(),
                child: None,
                tab: false,
            },
            cx,
        )
    }
    pub(super) fn drop_tab(
        &self,
        d: Stateful<Div>,
        index: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let Some(g) = self.groups.get(index) else {
            return d;
        };
        let target = Destination {
            group: g.id.clone(),
            parent: g.path.clone(),
            child: None,
            tab: true,
        };
        let local = g.id.clone();
        let external = local.clone();
        let d = d
            .on_drag_move(cx.listener(move |s, e: &DragMoveEvent<Payload>, w, cx| {
                if e.dragged_item()
                    .downcast_ref::<Payload>()
                    .is_some_and(|d| d.snapshot.get().is_some())
                {
                    s.hover_tab(&local, e, w, cx)
                }
            }))
            .on_drag_move(
                cx.listener(move |s, e: &DragMoveEvent<ExternalPaths>, w, cx| {
                    s.hover_tab(&external, e, w, cx)
                }),
            )
            .on_file_drop_exit(cx.listener(|s, _, _, _| s.drag.hover = None));
        self.bind_drop(d, target, cx)
    }
    fn hover_tab<T: 'static>(
        &mut self,
        id: &str,
        event: &DragMoveEvent<T>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.drag.hover.as_ref().is_some_and(|(key, _)| key == id);
        let bounds = event.bounds;
        if !self.accepts_drag()
            || !bounds.contains(&event.event.position)
            || self.groups.get(self.active).is_none_or(|g| g.id == id)
        {
            if current {
                self.drag.hover = None;
            }
            return;
        }
        if current {
            return;
        }
        let key = id.to_owned();
        let task = cx.spawn_in(w, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update_in(cx, |s, w, cx| {
                if s.drag.hover.as_ref().is_none_or(|(k, _)| k != &key) {
                    return;
                }
                s.drag.hover = None;
                if s.accepts_drag()
                    && cx.has_active_drag()
                    && bounds.contains(&w.mouse_position())
                    && let Some(i) = s.groups.iter().position(|g| g.id == key)
                    && i != s.active
                {
                    s.switch(i, w, cx);
                }
            });
        });
        self.drag.hover = Some((id.to_owned(), task));
    }

    fn bind_drop(&self, d: Stateful<Div>, dest: Destination, cx: &Context<Self>) -> Stateful<Div> {
        let highlight = dest.tab || dest.child.is_some();
        let mark = move |style: StyleRefinement| {
            if highlight {
                style
                    .bg(rgba(0x27998455))
                    .border_1()
                    .border_color(rgb(0x48d6b6))
            } else {
                style.border_1().border_color(rgb(0x31b79b))
            }
        };
        let internal = dest.clone();
        d.drag_over::<Payload>(move |s, _, _, _| mark(s))
            .drag_over::<ExternalPaths>(move |s, _, _, _| mark(s))
            .on_drop(cx.listener(move |s, payload: &Payload, w, cx| {
                cx.stop_propagation();
                s.drag.hover = None;
                let Some(gesture) = payload
                    .snapshot
                    .get()
                    .filter(|_| super::super::drag_out::can_drop_here(w))
                else {
                    return;
                };
                let snap = &gesture.data;
                if payload.origin != cx.weak_entity() || !snap.unchanged(s) {
                    s.error = stale();
                    cx.notify();
                    return;
                }
                s.commit_drop(
                    snap.items.keys().cloned().collect(),
                    &internal,
                    w.modifiers().shift,
                    cx,
                );
            }))
            .on_drop(cx.listener(move |s, files: &ExternalPaths, w, cx| {
                cx.stop_propagation();
                s.drag.hover = None;
                if files.paths().len() > 20_000 {
                    return;
                }
                let Some(paths) = files
                    .paths()
                    .iter()
                    .map(|p| p.to_str().map(str::to_owned))
                    .collect::<Option<Vec<_>>>()
                else {
                    return;
                };
                // A gesture exported to OLE may return to this very window.
                // Accept only the exact payload offered at the start.
                if let Some(snap) = &s.drag.outgoing
                    && (snap.items.len() != paths.len()
                        || paths.iter().any(|p| !snap.items.contains_key(p))
                        || !snap.unchanged(s))
                {
                    s.error = stale();
                    cx.notify();
                    return;
                }
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
                // Once exported, our OLE data promises COPY only. Internal
                // payloads above still honor Shift for a genuine move.
                let moving = s.drag.outgoing.is_none()
                    && (w.modifiers().shift || unsafe { GetAsyncKeyState(VK_SHIFT as i32) < 0 });
                s.commit_drop(paths, &dest, moving, cx);
            }))
    }
    fn commit_drop(
        &mut self,
        paths: Vec<String>,
        dest: &Destination,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_drag() {
            return;
        }
        let Some(target) = dest.resolve(self) else {
            self.error = stale();
            cx.notify();
            return;
        };
        match prepare_drop(paths, &target, &self.roots) {
            Some(paths) if !paths.is_empty() => self.transfer(paths, target, moving, cx),
            Some(_) => {}
            None => {
                self.error = t("不能放到这里", "Cannot drop here").to_owned();
                cx.notify();
            }
        }
    }
    fn export(&mut self, event: &DragMoveEvent<Payload>, w: &mut Window, cx: &mut Context<Self>) {
        if event.event.pressed_button != Some(MouseButton::Left) || self.drag.outgoing.is_some() {
            return;
        }
        if let Some(payload) = event.dragged_item().downcast_ref::<Payload>()
            && payload.origin == cx.weak_entity()
            && let Some(gesture) = payload.snapshot.get()
        {
            gesture.check(self, event.event.position, w, cx);
        }
    }
}
impl Source for Board {
    type Snapshot = Arc<Selection>;
    fn valid(&self, snap: &Self::Snapshot) -> bool {
        self.accepts_drag() && self.drag.outgoing.is_none() && snap.unchanged(self)
    }
    fn paths(&self, snap: &Self::Snapshot) -> Vec<String> {
        snap.items.keys().cloned().collect()
    }
    fn begin_ole(&mut self, snap: &Self::Snapshot) {
        self.drag.hover = None;
        self.drag.outgoing = Some(snap.clone());
    }
    fn end_ole(&mut self) {
        self.drag.outgoing = None;
    }
    fn failed(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = message;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::prepare_drop;
    fn send(paths: &[&str], target: &str) -> Option<Vec<String>> {
        prepare_drop(paths.iter().map(|v| v.to_string()).collect(), target, &[])
    }
    #[test]
    fn no_self_drop_or_descendant_even_on_case_change() {
        assert_eq!(send(&[r"D:\T\Game"], r"d:\t\game"), None);
        assert_eq!(send(&[r"D:\T\Game"], r"d:\T\Game\Sub"), None);
        assert!(send(&[r"D:\T\Game"], r"D:\T\Game2").is_some());
        assert_eq!(send(&[r"D:\T\a.txt"], r"d:\t"), Some(vec![]));
    }
    #[test]
    fn mixed_sources_filter_same_parent_and_duplicates() {
        assert_eq!(
            send(
                &[r"C:\工作\1.txt", r"D:\tmp\a.bin", r"C:\工作\1.txt"],
                r"D:\tmp"
            ),
            Some(vec![String::from(r"C:\工作\1.txt")])
        );
    }
    #[test]
    fn scoped_drops_do_not_escape_the_test_root() {
        let roots = [String::from(r"D:\demo")];
        let paths = vec![String::from(r"D:\demo\a\foo.txt")];
        assert!(prepare_drop(paths.clone(), r"d:\demo\b", &roots).is_some());
        assert!(prepare_drop(paths.clone(), r"D:\demo\b\..\outside", &roots).is_none());
        assert!(prepare_drop(paths.clone(), r"D:\demo2", &roots).is_none());
        assert!(
            prepare_drop(vec![String::from(r"D:\outside.txt")], r"D:\demo\b", &roots).is_none()
        );
    }
}
