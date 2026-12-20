//! Drag payloads are assembled once, at drag start, not once per visible row.
use super::*;
use std::cell::OnceCell;

struct Files {
    source: WeakEntity<Browser>,
    generation: u64,
    at: usize,
    path: String,
    snapshot: OnceCell<Vec<(String, bool)>>,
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
        self.generation == src.generation
            && !src.busy
            && !src.ops.active()
            && !src.ops.modal()
            && self.snapshot.get().is_some_and(|items| {
                !items.is_empty()
                    && items.len() == src.selected.len()
                    && items.iter().zip(&src.selected).all(|((path, dir), index)| {
                        src.rows
                            .get(*index)
                            .is_some_and(|r| r.path == *path && r.dir == *dir)
                    })
            })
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
                            src.selected
                                .iter()
                                .map(|i| (src.rows[*i].path.clone(), src.rows[*i].dir))
                                .collect()
                        });
                        if items.len() > 1 {
                            format!("{} {}", items.len(), t("项", "items"))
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
                .on_drop(move |drag: &Files, _, cx| {
                    cx.stop_propagation();
                    if drag.source == receiver {
                        return;
                    }
                    if let Ok(Some(paths)) = drag.source.read_with(cx, |src, _| {
                        drag.unchanged(src).then(|| src.operation_paths())
                    }) {
                        let _ = receiver.update(cx, |s, cx| s.add_to_shelf(paths, cx));
                    }
                })
                .on_drop(cx.listener(move |s, paths: &ExternalPaths, _, cx| {
                    cx.stop_propagation();
                    if files::drag::active() || EXPORTING.load(Ordering::Acquire) {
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
                    let Some(items) = drag.snapshot.get() else {
                        return;
                    };
                    // A drag that ends back in this directory must not create duplicates.
                    if same_parent(items, &target) || items.iter().any(|(p, _)| p == &target) {
                        return;
                    }
                    src.transfer_to(target.clone(), moving, w, cx);
                });
            })
            .on_drop(cx.listener(move |dst, paths: &ExternalPaths, w, cx| {
                cx.stop_propagation();
                if dst.generation != generation
                    || dst.busy
                    || files::drag::active()
                    || EXPORTING.load(Ordering::Acquire)
                {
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

// The Windows backend in GPUI 0.3 only accepts native drops. Once a
// pointer actually leaves our client, transfer ownership to the Windows
// shell on a dedicated STA. Never enter its nested loop inside GPUI's input
// callback. Our shelf/desktop source offers CF_HDROP with COPY only.
use std::sync::atomic::{AtomicBool, Ordering};
static EXPORTING: AtomicBool = AtomicBool::new(false);
struct Export;
impl Drop for Export {
    fn drop(&mut self) {
        EXPORTING.store(false, Ordering::Release);
    }
}

fn export_copy(
    hwnd: isize,
    paths: Vec<String>,
    ticket: Option<Value>,
    started: std::time::Instant,
) -> Result<(), String> {
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    let payload = if let Some(ticket) = ticket {
        files::drag::prepare(&json!({"paths":paths,"shelf":ticket}))?
    } else {
        files::drag::desktop(&paths)?
    };
    // Don't begin a second, unrelated gesture if a source volume was slow.
    if started.elapsed() > Duration::from_millis(650) {
        return Ok(());
    }
    unsafe { OleInitialize(None) }.map_err(|e| e.to_string())?;
    // Prepared::start rechecks the foreground HWND, physical mouse button and Escape.
    let result = payload.start(hwnd as _).map(drop);
    unsafe { OleUninitialize() };
    result
}

impl Browser {
    fn start_export(
        &mut self,
        event: &DragMoveEvent<Files>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
        if self.is_shelf_panel()
            && let Some(drag) = event.dragged_item().downcast_ref::<Files>()
            && drag.source != cx.weak_entity()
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
        if event.event.pressed_button != Some(MouseButton::Left)
            || Bounds::new(Point::default(), w.viewport_size()).contains(&event.event.position)
        {
            return;
        }
        let Some(drag) = event.dragged_item().downcast_ref::<Files>() else {
            return;
        };
        let Some(hwnd) = placement::hwnd(w) else {
            return;
        };
        if drag.source != cx.weak_entity()
            || !drag.unchanged(self)
            || unsafe { GetCapture() } != hwnd as _
            || !cx.has_active_drag()
            || EXPORTING.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let guard = Export;
        let paths = drag
            .snapshot
            .get()
            .unwrap()
            .iter()
            .map(|(path, _)| path.clone())
            .collect();
        let shelf = (self.source == "shelf").then(|| self.shelf_request());
        if !cx.stop_active_drag(w) {
            return;
        }
        unsafe { ReleaseCapture() };
        let started = std::time::Instant::now();
        self.perform_job(
            t("正在复制…", "Copying…"),
            "",
            false,
            move || {
                let _guard = guard;
                std::thread::Builder::new()
                    .name("native-file-drag".into())
                    .spawn(move || export_copy(hwnd, paths, shelf, started))
                    .map_err(|e| e.to_string())?
                    .join()
                    .map_err(|_| {
                        t(
                            "操作已取消或未全部完成。",
                            "The operation was cancelled or only partially completed.",
                        )
                        .to_string()
                    })?
            },
            cx,
        );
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
