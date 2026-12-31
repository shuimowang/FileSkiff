//! One transient snapshot per process, independent of the user's own pins.
//! Refresh on demand; the Shell never runs on the rendering thread.
use super::{appearance::Palette, *};
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

#[derive(Default)]
struct Snapshot {
    folders: Vec<String>,
    requested: Option<Instant>,
    busy: bool,
    failed: bool,
    generation: u64,
    loaded: bool,
}
struct Shared(Entity<Snapshot>);
impl Global for Shared {}
#[derive(Default)]
pub(super) struct View {
    pins: Option<Entity<Snapshot>>,
    watch: Option<Subscription>,
    folded: bool,
}

// A completed write must supersede a read already in flight. The writer
// has verified this exact folder; preserve the Shell order on the next read.
pub(super) fn publish(path: String, add: bool, cx: &mut App) {
    let Some(state) = cx.try_global::<Shared>().map(|v| v.0.clone()) else {
        return;
    };
    state.update(cx, |s, cx| {
        s.generation = s.generation.wrapping_add(1);
        s.busy = false;
        s.requested = None;
        let key = files::path_key(Path::new(&path));
        let exists = |p: &String| files::path_key(Path::new(p)) == key;
        if add {
            if !s.folders.iter().any(exists) {
                s.folders.push(path);
            }
        } else {
            s.folders.retain(|p| !exists(p));
        }
        s.failed = false;
        cx.notify();
    });
}

/// Indices refer to the original favorites array so dragging a workspace
/// favorite never uses a filtered row number. In pickers, Shell order wins,
/// while the localized names of known folders and volumes are preserved.
pub(super) struct Groups {
    pub(super) local: Vec<usize>,
    pins: Vec<(String, String)>,
}
fn group_places(paths: &[String], favorites: &[(String, String)], picker: bool) -> Groups {
    let mut local: Vec<_> = (0..favorites.len()).collect();
    if paths.is_empty() {
        return Groups {
            local,
            pins: Vec::new(),
        };
    }
    let labels: HashMap<_, _> = favorites
        .iter()
        .map(|(label, p)| (files::path_key(Path::new(p)), label))
        .collect();
    let mut seen = HashSet::new();
    let mut pins = Vec::with_capacity(paths.len());
    for path in paths {
        let key = files::path_key(Path::new(path));
        let known = labels.get(&key);
        if (!picker && known.is_some()) || !seen.insert(key) {
            continue;
        }
        let label = known.copied().cloned().unwrap_or_else(|| {
            Path::new(path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(path)
                .to_owned()
        });
        pins.push((label, path.clone()));
    }
    if picker {
        local.retain(|&i| !seen.contains(&files::path_key(Path::new(&favorites[i].1))));
    }
    Groups { local, pins }
}

impl Browser {
    pub(super) fn refresh_explorer_pins(&mut self, force: bool, cx: &mut Context<Self>) {
        if !self.session.roots.is_empty() || !self.session.options.explorer_pins {
            self.win_places = Default::default();
            return;
        }
        let state = if let Some(v) = cx.try_global::<Shared>() {
            v.0.clone()
        } else {
            let state = cx.new(|_| Snapshot::default());
            cx.set_global(Shared(state.clone()));
            state
        };
        if self.win_places.watch.is_none() {
            self.win_places.watch = Some(cx.observe(&state, |_, _, cx| cx.notify()));
            self.win_places.pins = Some(state.clone());
        }
        let current = state.read(cx);
        if current.busy
            || (!force
                && current
                    .requested
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(850)))
        {
            return;
        }
        let generation = state.update(cx, |s, _| {
            s.busy = true;
            s.requested = Some(Instant::now());
            s.generation
        });
        let weak = state.downgrade();
        let fetch = cx
            .background_executor()
            .spawn(async { crate::explorer_pins::folders() });
        cx.spawn(async move |_, cx| {
            let found = fetch.await;
            let _ = weak.update(cx, |s, cx| {
                if generation != s.generation {
                    return;
                }
                s.busy = false;
                s.failed = found.is_err();
                if let Ok(folders) = found {
                    s.folders = folders;
                    s.loaded = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn explorer_pin_state(&self, path: &str, cx: &App) -> Option<bool> {
        if !self.session.options.explorer_pins || !self.session.roots.is_empty() {
            return Some(false);
        }
        let view = self.win_places.pins.as_ref()?.read(cx);
        if !view.loaded {
            return view.failed.then_some(false);
        }
        let key = files::path_key(Path::new(path));
        Some(
            view.folders
                .iter()
                .any(|v| files::path_key(Path::new(v)) == key),
        )
    }

    pub(super) fn use_explorer_pins(&self, path: &str, cx: &App) -> bool {
        self.session.options.explorer_pins
            && self.session.roots.is_empty()
            && self.win_places.pins.as_ref().is_none_or(|v| {
                let state = v.read(cx);
                state.loaded || !state.failed
            })
            && crate::explorer_pins::supported(Path::new(path))
    }

    pub(super) fn place_groups(&self, cx: &App) -> Groups {
        let paths = self
            .win_places
            .pins
            .as_ref()
            .filter(|_| self.session.options.explorer_pins && self.session.roots.is_empty())
            .map(|pins| pins.read(cx).folders.as_slice())
            .unwrap_or_default();
        group_places(paths, &self.sidebar, self.session.mode != Mode::Browse)
    }

    pub(super) fn with_explorer_pins(
        &mut self,
        mut side: Stateful<Div>,
        groups: &Groups,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let rows = &groups.pins;
        if rows.is_empty() {
            return side;
        }
        let browse = self.session.mode == Mode::Browse;
        let title = t("快速访问", "Quick access");
        let tip = if self
            .win_places
            .pins
            .as_ref()
            .is_some_and(|pins| pins.read(cx).failed)
        {
            t(
                "刷新失败，保留上次的固定项。",
                "Could not refresh. Showing the last known pins.",
            )
        } else if !browse {
            t(
                "双向同步 Windows 快速访问",
                "Sync Quick access with Windows",
            )
        } else {
            t(
                "Windows 已固定的文件夹，已隐藏与常用位置重复的项。",
                "Pinned in Windows. Folders already in Favorites are hidden here.",
            )
        };
        let folded = self.win_places.folded;
        side = side.child(
            div()
                .id("windows-pinned")
                .role(Role::Button)
                .aria_label(title)
                .aria_expanded(!folded)
                .flex()
                .flex_shrink_0()
                .items_center()
                .h(px(if browse { 26. } else { 20. }))
                .mt(px(if browse { 8. } else { 3. }))
                .gap_1()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(move |d| d.bg(p.over))
                .text_color(p.dim)
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .tooltip(view::hint(tip, "F5"))
                .child(div().flex_1().truncate().child(title))
                .child(rows.len().to_string())
                .child(view::glyph(if folded { "\u{e76c}" } else { "\u{e70d}" }).text_size(px(10.)))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.win_places.folded = !s.win_places.folded;
                    if !s.win_places.folded {
                        s.refresh_explorer_pins(false, cx);
                    }
                    cx.notify();
                })),
        );
        if folded {
            return side;
        }
        for (i, (label, path)) in rows.iter().enumerate() {
            let path = path.clone();
            let active = self.source.is_empty() && path.eq_ignore_ascii_case(&self.session.path);
            let icon = self.icons.place_icon(&path, browse, cx);
            side = side.child(
                div()
                    .id(("explorer-pin", i))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .map(|d| self.place_controls(d, path.clone(), cx))
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(if browse { 8. } else { 6. }))
                    .rounded_md()
                    .px_2()
                    .h(px(if browse { 30. } else { appearance::PICKER_LINK }))
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.soft).text_color(p.active))
                    .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                    .tooltip(view::fixed_hint(path.clone(), ""))
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(label.clone()),
                    )
                    .child(
                        view::glyph("\u{e718}")
                            .text_size(px(11.))
                            .text_color(p.subtle),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| s.go(path.clone(), w, cx))),
            );
        }
        side
    }
}

#[cfg(test)]
mod tests {
    use super::group_places;
    #[test]
    fn only_picker_prioritizes_pins_preserving_shell_order_and_drive_labels() {
        let local = vec![
            ("文档".into(), r"C:\Docs".into()),
            ("Data (E:)".into(), r"E:\".into()),
            ("Other".into(), r"C:\Extra".into()),
        ];
        let paths = [r"E:\", r"c:\docs", r"D:\Work", r"d:\work", r"F:\"].map(String::from);
        let browse = group_places(&paths, &local, false);
        assert_eq!(browse.local, [0, 1, 2]);
        assert_eq!(
            browse.pins.iter().map(|v| v.1.as_str()).collect::<Vec<_>>(),
            [r"D:\Work", r"F:\"]
        );
        let picker = group_places(&paths, &local, true);
        assert_eq!(picker.local, [2]);
        assert_eq!(
            picker.pins.iter().map(|v| v.0.as_str()).collect::<Vec<_>>(),
            ["Data (E:)", "文档", "Work", r"F:\"]
        );
        assert_eq!(picker.pins[1].1, paths[1]);
        let off = group_places(&[], &local, true);
        assert!(off.pins.is_empty());
        assert_eq!(off.local, [0, 1, 2]);
    }
}
