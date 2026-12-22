//! Per-workspace preferences. Rendering into a smaller viewport must not
//! overwrite the user's preferred sizes when they maximize the window again.
use super::*;

#[derive(Default)]
pub(super) struct Widths {
    rail: Option<f32>,
    preview: Option<f32>,
    left_fraction: Option<f32>,
    shelf: Option<f32>,
}

pub(super) struct Layout {
    pub rail: f32,
    pub preview: f32,
    pub left: f32,
    pub right: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Edge {
    Rail,
    Preview,
    Split,
    Shelf,
}

struct Resize(EntityId, Edge);

impl Widths {
    pub(super) fn layout(
        &self,
        width: f32,
        rail: bool,
        preview: bool,
        split: bool,
        shelf: bool,
    ) -> Layout {
        let rail = if rail {
            self.rail
                .unwrap_or(RAIL_WIDTH)
                .clamp(158., 340.)
                .min(width * 0.29)
        } else {
            0.
        };
        let available = (width - rail).max(0.);
        let preview = if preview {
            let keep = if split { 449_f32 } else { 300_f32 };
            self.preview
                .unwrap_or_else(|| (width * 0.286).clamp(285., 388.))
                .clamp(216., 620.)
                .min(width * 0.45)
                .min(available - keep.min(available * 0.62))
        } else {
            0.
        };
        let panes = (available - preview - if split { 1. } else { 0. }).max(0.);
        let min = (panes / 2.).min(224.);
        let right = if !split {
            0.
        } else if shelf {
            self.shelf.map_or(panes / 2., |right| {
                right.clamp(290., 900.).min(panes * 0.55).min(panes - min)
            })
        } else {
            (panes * (1. - self.left_fraction.unwrap_or(0.5))).clamp(min, panes - min)
        };
        Layout {
            rail,
            preview,
            left: panes - right,
            right,
        }
    }
}

impl Workspace {
    pub(super) fn can_resize(&self, cx: &App) -> bool {
        !self.drawer
            && !self.task_panel
            && self.viewer.is_none()
            && self.services.is_none()
            && self.settings.is_none()
            && self.tab_menu.is_none()
            && !self.locked(cx)
            && self.current().read(cx).marquee.is_none()
    }

    pub(super) fn grip(
        &self,
        edge: Edge,
        at: f32,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let owner = cx.entity().entity_id();
        div()
            .id(("resize", edge as usize))
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(at - 3.))
            .w(px(7.))
            .occlude()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |s| s.bg(p.active.opacity(0.5)))
            .tooltip(view::hint(
                t(
                    "拖动调整宽度，双击恢复默认",
                    "Drag to resize. Double-click to reset.",
                ),
                "",
            ))
            .on_click(cx.listener(move |s, ev: &ClickEvent, _, cx| {
                cx.stop_propagation();
                if ev.click_count() == 2 && s.can_resize(cx) {
                    match edge {
                        Edge::Rail => s.widths.rail = None,
                        Edge::Preview => s.widths.preview = None,
                        Edge::Split => s.widths.left_fraction = None,
                        Edge::Shelf => s.widths.shelf = None,
                    }
                    cx.notify();
                }
            }))
            .on_drag(Resize(owner, edge), |_, _, _, cx| cx.new(|_| Empty))
            .on_drag_move(cx.listener(move |s, ev: &DragMoveEvent<Resize>, w, cx| {
                let drag = ev.drag(cx);
                if drag.0 != owner || drag.1 != edge || !s.can_resize(cx) {
                    return;
                }
                let width = f32::from(w.viewport_size().width);
                let x = f32::from(ev.event.position.x).clamp(0., width);
                let layout = s.widths.layout(
                    width,
                    s.rail && !s.compact_navigation(width),
                    s.preview_open,
                    s.tab().split || s.shelf.is_some(),
                    s.shelf.is_some(),
                );
                match edge {
                    Edge::Rail => s.widths.rail = Some(x.clamp(158., 340.).min(width * 0.29)),
                    Edge::Preview => {
                        s.widths.preview = Some((width - x).clamp(216., 620.).min(width * 0.45))
                    }
                    Edge::Shelf => {
                        s.widths.shelf = Some((width - x - layout.preview - 1.).clamp(290., 900.))
                    }
                    Edge::Split => {
                        let panes = (layout.left + layout.right).max(1.);
                        let min = (224. / panes).min(0.5);
                        s.widths.left_fraction =
                            Some(((x - layout.rail) / panes).clamp(min, 1. - min));
                    }
                }
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::Widths;

    #[test]
    fn constrained_widths_do_not_overlap_or_erase_preferences() {
        let sizes = Widths {
            rail: Some(300.),
            preview: Some(500.),
            left_fraction: Some(0.6),
            shelf: Some(400.),
        };
        for width in [540., 640., 830., 970., 1120., 1920.] {
            for shelf in [false, true] {
                let r = sizes.layout(width, width >= 970., true, true, shelf);
                assert!(r.left > 0. && r.right > 0. && r.preview > 0.);
                assert!((r.rail + r.left + r.right + r.preview + 1. - width).abs() < 0.01);
            }
        }
        let r = sizes.layout(1920., true, true, true, true);
        assert_eq!((r.rail, r.preview, r.right), (300., 500., 400.));
    }
}
