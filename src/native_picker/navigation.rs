// All tabs share one asynchronous volume probe. Don't touch removable
// drives or network shares just to render a capacity bar.
#[derive(Default, Clone)]
struct Places {
    fixed: Vec<String>,
    quick: Vec<(String, String)>,
    drives: Vec<(String, String, Option<(u64, u64)>)>,
}
struct PlacesCache(Entity<Places>);
impl Global for PlacesCache {}
fn known_locations(cx: &mut App) -> Entity<Places> {
    if let Some(v) = cx.try_global::<PlacesCache>() {
        return v.0.clone();
    }
    let cache = cx.new(|_| Places::default());
    cx.set_global(PlacesCache(cache.clone()));
    let dest = cache.downgrade();
    cx.spawn(async move |cx| {
        loop {
            let result = cx
                .background_executor()
                .spawn(async {
                    let mut view = Places::default();
                    for entry in files::locations() {
                        if matches!(entry.kind, "desktop" | "documents" | "downloads") {
                            view.quick.push((entry.kind.into(), entry.path));
                        } else if matches!(entry.kind, "drive" | "systemDrive") {
                            if entry.fixed {
                                view.fixed.push(entry.path.clone());
                            }
                            let info = entry
                                .fixed
                                .then(|| files::drive_space(&entry.path).ok())
                                .flatten()
                                .filter(|v| v.total > 0)
                                .map(|v| (v.available, v.total));
                            view.drives.push((entry.name, entry.path, info));
                        }
                    }
                    view
                })
                .await;
            if dest
                .update(cx, |v, cx| {
                    *v = result;
                    cx.notify();
                })
                .is_err()
            {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_secs(45))
                .await;
        }
    })
    .detach();
    cache
}

impl Browser {
    pub(super) fn place_controls(
        &self,
        row: Stateful<Div>,
        path: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.session.mode != Mode::Browse {
            return row;
        }
        let middle = path.clone();
        let row = self.drop_area(row, Some(path.clone()), cx);
        row.on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |_, _, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
                cx.emit(PaneEvent::OpenTab(middle.clone()));
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |_, e: &MouseDownEvent, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
                cx.emit(PaneEvent::PlaceMenu(path.clone(), e.position));
            }),
        )
    }

    fn observe_places(&mut self, cx: &mut Context<Self>) -> Entity<Places> {
        let places = known_locations(cx);
        if self.places_watch.is_none() {
            self.places_watch = Some(cx.observe(&places, |_, _, cx| cx.notify()));
        }
        places
    }

    // Match the indexer's fixed-drive policy. Keep isolated index roots
    // isolated even when another pane has already warmed the sidebar cache.
    pub(super) fn search_roots(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        if !self.session.roots.is_empty() {
            return self.session.roots.clone();
        }
        self.observe_places(cx).read(cx).fixed.clone()
    }

    fn quick_folders(&mut self, p: Palette, shelf_open: bool, cx: &mut Context<Self>) -> Div {
        let places = self.observe_places(cx);
        let mut panel = div().flex().flex_col().gap_1().flex_none();
        let shortcuts = [
            ("desktop", "\u{e7f4}", t("桌面", "Desktop"), p.desktop),
            ("downloads", "\u{e896}", t("下载", "Downloads"), p.downloads),
            ("documents", "\u{e8a5}", t("文档", "Documents"), p.documents),
            ("recent", "\u{e81c}", t("最近", "Recent"), p.recent),
            ("shelf", "\u{e7b8}", t("暂存", "Shelf"), p.warning),
            ("bin", "\u{e74d}", t("回收站", "Recycle Bin"), p.bin),
        ];
        for row in shortcuts.chunks(3) {
            let mut strip = div().flex().gap_1().h(px(54.)).flex_none();
            for &(id, icon, label, color) in row {
                let target = places
                    .read(cx)
                    .quick
                    .iter()
                    .find(|(kind, _)| kind == id)
                    .map(|(_, v)| v.clone());
                let folder = matches!(id, "desktop" | "downloads" | "documents");
                let active = target.as_ref().is_some_and(|s| {
                    s.eq_ignore_ascii_case(&self.session.path) && self.source.is_empty()
                }) || self.source == id
                    || (id == "shelf" && shelf_open);
                let title = target.clone().unwrap_or_else(|| label.to_owned());
                strip = strip.child(
                    div()
                        .id(id)
                        .role(Role::Button)
                        .aria_label(label)
                        .when_some(target.clone(), |row, path| {
                            self.place_controls(row, path, cx)
                        })
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap_1()
                        .rounded_md()
                        .cursor_pointer()
                        .when(active, |v| v.bg(p.soft))
                        .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                        .tooltip(hint(title, if id == "shelf" { "F3" } else { "" }))
                        .child(
                            glyph(icon)
                                .text_color(color)
                                .text_size(px(17.))
                                .line_height(px(20.)),
                        )
                        .child(
                            div()
                                .text_size(px(if crate::i18n::tag().starts_with("zh") {
                                    META
                                } else {
                                    11.
                                }))
                                .line_height(px(16.))
                                .text_color(if active { p.active } else { p.ink })
                                .truncate()
                                .child(label),
                        )
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(path) = &target {
                                s.go(path.clone(), w, cx)
                            } else if !folder {
                                s.browse_source(id, w, cx)
                            }
                        })),
                );
            }
            panel = panel.child(strip);
        }
        panel
    }

    fn drive_panel(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let places = known_locations(cx);
        let mut panel = div().flex().flex_col().gap_1().mt_2().flex_none();
        let drives = places.read(cx).drives.clone();
        if drives.is_empty() {
            return panel;
        }
        panel = panel.child(
            div()
                .flex()
                .justify_between()
                .px_2()
                .text_color(p.dim)
                .text_size(px(META))
                .font_weight(FontWeight::MEDIUM)
                .line_height(px(18.))
                .child(t("驱动器", "Drives"))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::NORMAL)
                        .text_color(p.subtle)
                        .child(t("可用空间", "Free space")),
                ),
        );
        for (i, (label, path, usage)) in drives.into_iter().enumerate() {
            let selected = self.source.is_empty() && self.session.path.eq_ignore_ascii_case(&path);
            let icon = self.icons.icon(&path, true, cx);
            let mut line = div().flex().gap_1().items_center().child(icon).child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .child(label),
            );
            let mut row = div()
                .id(("volume", i))
                .map(|row| self.place_controls(row, path.clone(), cx))
                .flex()
                .flex_col()
                .justify_center()
                .h(px(36.))
                .gap_1()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(selected, |d| d.bg(p.soft))
                .hover(move |v| v.bg(if selected { p.soft } else { p.over }));
            if let Some((available, total)) = usage {
                let fraction = (1. - (available as f64 / total as f64)).clamp(0., 1.) as f32;
                let tint = if fraction > 0.9 {
                    p.danger
                } else if fraction > 0.8 {
                    p.warning
                } else {
                    p.active
                };
                let hint = format!(
                    "{}  {} / {}",
                    t("可用空间", "Free space"),
                    bytes(available),
                    bytes(total)
                );
                line = line.child(
                    div()
                        .text_size(px(11.))
                        .text_color(p.dim)
                        .child(bytes(available)),
                );
                row =
                    row.tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                        .child(line)
                        .child(div().pl(px(22.)).w_full().child(
                            div().h(px(2.)).rounded_full().w_full().bg(p.edge).child(
                                div().h_full().rounded_full().w(relative(fraction)).bg(tint),
                            ),
                        ));
            } else {
                row = row.child(line)
            }
            panel = panel
                .child(row.on_click(cx.listener(move |s, _, w, cx| s.go(path.clone(), w, cx))));
        }
        panel
    }
}
