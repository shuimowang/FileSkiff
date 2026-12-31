//! Lightweight, per-picker counts. Never enumerate Downloads just to open
//! a picker, or verify hundreds of shelf entries while drawing the sidebar.
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub(super) rail_scroll: ScrollHandle,
    shelf: Option<usize>,
    downloads: Option<usize>,
}

impl Browser {
    pub(super) fn load_picker_sources(&self, cx: &mut Context<Self>) {
        if self.session.mode == Mode::Browse || self.source == "shelf" {
            return;
        }
        let picker = self.session.picker.clone();
        let roots = self.session.roots.clone();
        let pending = cx.background_executor().spawn(async move {
            // "status" reads the shelf manifest only. Opening the source runs
            // "check" separately to verify every original path and identity.
            let list = crate::shelf::request(&json!({"action":"status"})).ok()?;
            Some(data::reference_rows(&list, true, &roots, picker.as_deref()).len())
        });
        cx.spawn(async move |this, cx| {
            if let Some(count) = pending.await {
                let _ = this.update(cx, |s, cx| {
                    // Never let the initial estimate overrule a checked count.
                    if s.shortcuts.shelf.is_none() {
                        s.shortcuts.shelf = Some(count);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn remember_source_count(&mut self) {
        if self.session.mode == Mode::Browse {
            return;
        }
        let count = self.error.is_empty().then_some(self.rows.len());
        match self.source.as_str() {
            "downloads" => self.shortcuts.downloads = count,
            "shelf" => self.shortcuts.shelf = count,
            _ => {}
        }
    }

    pub(super) fn source_count(&self, key: &str) -> Option<usize> {
        match key {
            "shelf" => self.shortcuts.shelf,
            "downloads" => self.shortcuts.downloads,
            _ => None,
        }
    }
}
