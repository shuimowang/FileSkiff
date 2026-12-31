//! Current-session destinations remain optional. Changing folder goes through
//! the same cancellable read as the address bar and never submits the dialog.
use super::appearance::Palette;
use super::*;

impl Browser {
    pub(super) fn save_places_row(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        if self.session.mode != Mode::Save || self.session.recipient.is_none() {
            return None;
        }
        let places = self.session.picker.as_ref()?.save_places();
        let mut buttons = div().flex().flex_1().min_w_0().gap_2().items_center();
        let mut count = 0;
        for (index, path) in places.iter().enumerate() {
            if !data::in_scope(path, &self.session.roots) {
                continue;
            }
            let current = self.source.is_empty() && self.session.path == *path;
            let folder = path.clone();
            let label = place_label(path, places);
            buttons = buttons.child(
                div()
                    .id(("save-location", index))
                    .role(Role::Button)
                    .aria_label(path.clone())
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap_1()
                    .rounded_md()
                    .px_2()
                    .h(px(28.))
                    .text_color(if current { p.active } else { p.ink })
                    .when(current, |b| b.bg(p.soft))
                    .when(!current, |b| {
                        b.cursor_pointer().hover(move |e| e.bg(p.over))
                    })
                    .tooltip(view::fixed_hint(path.clone(), ""))
                    .child(view::glyph("\u{e8b7}").text_color(p.active))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(label),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !current
                            && !s.saving
                            && !s.creating
                            && s.overwrite.is_none()
                            && !s.address.checking()
                            && !s.session.picker().closing()
                        {
                            s.load_known(folder.clone(), Vec::new(), 0, w, cx);
                        }
                    })),
            );
            count += 1;
        }
        if count == 0 {
            return None;
        }
        let clear = t(
            "清除此窗口和格式的最近位置",
            "Clear recent folders for this window and format",
        );
        Some(
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .gap_2()
                .px_3()
                .h(px(38.))
                .border_b_1()
                .border_color(p.divider)
                .bg(p.panel)
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(p.dim)
                        .child(t("本次会话选过", "Used this session")),
                )
                .child(buttons)
                .child(
                    view::icon_button("clear-save-places", "\u{e711}", p)
                        .role(Role::Button)
                        .aria_label(clear)
                        .tooltip(view::fixed_hint(clear, ""))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if !s.saving
                                && let Some(picker) = &s.session.picker
                            {
                                picker.clear_save_places();
                                cx.notify();
                            }
                        })),
                ),
        )
    }
}

fn place_label(folder: &str, places: &[String]) -> String {
    let path = Path::new(folder);
    let Some(name) = path.file_name() else {
        return folder.to_owned();
    };
    if places
        .iter()
        .any(|other| other != folder && Path::new(other).file_name() == Some(name))
    {
        // Same-name destinations need their parent, and sometimes even the
        // drive. The row elides the middle and always exposes the entire path.
        return folder.to_owned();
    }
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::place_label;
    #[test]
    fn same_folder_names_remain_distinguishable() {
        let paths: Vec<_> = [r"D:\work\out", r"C:\home\out", r"C:\data"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(place_label(&paths[0], &paths), paths[0]);
        assert_eq!(place_label(&paths[1], &paths), paths[1]);
        assert_eq!(place_label(&paths[2], &paths), "data");
        assert_eq!(place_label(r"E:\", &paths), r"E:\");
    }
}
