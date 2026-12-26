//! Menu choices and archive associations are independent. Each edit is
//! validated against its own snapshot so one card cannot rebind the other.
use super::{
    pages::{row, separator},
    *,
};
use crate::{
    native_picker::settings::{card, note},
    shell_menu::{association::FORMATS, choices},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Choices {
    Menu,
    Formats,
}

fn entries(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn selected(names: &[String], id: &str) -> bool {
    names.iter().any(|name| name == id)
}

fn format_name(extension: &str) -> String {
    if extension == "7z" {
        extension.to_string()
    } else {
        extension.to_ascii_uppercase()
    }
}

impl Choices {
    fn snapshot(self, info: &Value) -> Value {
        match self {
            Self::Menu => shell_state(info, false),
            Self::Formats => info["association"].clone(),
        }
    }

    fn writable(self, info: &Value) -> bool {
        match self {
            // A checkbox is not a request to repair a partial registration
            // or move a different installation's menu to this executable.
            Self::Menu => {
                writable(info, false)
                    && info["menuItems"].is_array()
                    && info["partial"] != true
                    && info["stale"] != true
            }
            Self::Formats => {
                let assoc = &info["association"];
                info["associationError"].is_null()
                    && assoc["enabled"].is_boolean()
                    && assoc["conflict"] == false
                    && assoc["formats"].is_array()
                    && assoc["defaults"].is_array()
            }
        }
    }

    fn change(self, info: &Value, selection: Vec<String>) -> Change {
        Change::Choices {
            kind: self,
            selected: selection,
            previous: self.snapshot(info),
        }
    }

    pub(super) fn request(
        self,
        info: &Value,
        previous: &Value,
        selection: Vec<String>,
    ) -> Result<Value, String> {
        if !self.writable(info) || &self.snapshot(info) != previous {
            return Err(t(
                "系统设置已变化，请刷新状态后重试。",
                "System settings changed. Refresh the status and try again.",
            )
            .into());
        }
        match self {
            Self::Menu => {
                Ok(json!({"action":"set","enabled":info["enabled"],"menuItems":selection}))
            }
            Self::Formats => Ok(json!({"action":"association","formats":selection})),
        }
    }
}

pub(super) struct Editors {
    open: Option<Choices>,
    pub(super) saving: bool,
    // These are tentative while disabled. Checking one here must never
    // register the app or change a user's existing default program.
    formats: Vec<String>,
}

impl Default for Editors {
    fn default() -> Self {
        Self {
            open: None,
            saving: false,
            formats: vec!["zip".into(), "7z".into()],
        }
    }
}

impl Editors {
    pub(super) fn observe(&mut self, info: &Value) {
        let formats = entries(&info["association"]["formats"]);
        if !formats.is_empty() {
            self.formats = formats;
        }
    }

    fn selection(&self, kind: Choices, info: &Value) -> Vec<String> {
        match kind {
            Choices::Menu => entries(&info["menuItems"]),
            Choices::Formats => self.formats.clone(),
        }
    }
}

impl SystemSettings {
    fn toggle_choice(&mut self, kind: Choices, id: &'static str, cx: &mut Context<Self>) {
        let info = &self.state.shell;
        if self.page != Section::Integration || !self.can_edit() || !kind.writable(info) {
            return;
        }
        let mut names = self.editors.selection(kind, info);
        if selected(&names, id) {
            if names.len() == 1
                || (kind == Choices::Formats
                    && selected(&entries(&info["association"]["defaults"]), id))
            {
                return;
            }
            names.retain(|name| name != id);
        } else {
            names.push(id.into());
        }
        if kind == Choices::Formats && info["association"]["enabled"] == false {
            self.editors.formats = names;
            cx.notify();
            return;
        }
        self.run(Some(kind.change(info, names)), cx);
    }

    pub(super) fn options_editor(&self, kind: Choices, p: Palette, cx: &mut Context<Self>) -> Div {
        let info = &self.state.shell;
        let expanded = self.editors.open == Some(kind);
        let (id, name) = match kind {
            Choices::Menu => ("menu-options", t("自定义菜单", "Customize menu")),
            Choices::Formats => (
                "archive-options",
                t("选择压缩格式", "Choose archive formats"),
            ),
        };
        let values = self.editors.selection(kind, info);
        let items = if kind == Choices::Menu {
            choices()
        } else {
            vec![]
        };
        let total = if kind == Choices::Menu {
            items.len()
        } else {
            FORMATS.len()
        };
        let disclosure = div()
            .id(id)
            .role(Role::Button)
            .aria_label(name)
            .aria_expanded(expanded)
            .tab_index(0)
            .rounded_md()
            .cursor_pointer()
            .focus_visible(move |d| d.bg(p.soft))
            .hover(move |d| d.bg(p.over))
            .flex()
            .items_center()
            .gap(px(12.))
            .py_3()
            .text_size(px(13.))
            .text_color(p.active)
            .child(
                glyph(if expanded { "\u{e70d}" } else { "\u{e76c}" })
                    .w(px(16.))
                    .text_size(px(11.)),
            )
            .child(name)
            .child(note(format!("{} / {total}", values.len()), p))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.editors.open = (!expanded).then_some(kind);
                cx.notify();
            }));
        let mut panel = div().flex().flex_col().flex_none().child(disclosure);
        if !expanded {
            return panel;
        }
        let editable = self.can_edit() && kind.writable(info);
        let defaults = entries(&info["association"]["defaults"]);
        let choice = |idx: usize, key: &'static str, label: String, cx: &mut Context<Self>| {
            let checked = selected(&values, key);
            let locked = kind == Choices::Formats && selected(&defaults, key);
            let last = checked && values.len() == 1;
            let active = editable && !locked && !last;
            let mut item = div()
                .id((id, idx))
                .role(Role::CheckBox)
                .aria_label(label.clone())
                .aria_toggled(checked.into())
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded_md()
                .min_w_0()
                .min_h(px(32.))
                .px_1()
                .py(px(4.))
                .text_size(px(13.))
                .line_height(px(19.))
                .child(
                    glyph(if checked { "\u{e73a}" } else { "\u{e739}" })
                        .flex_none()
                        .text_color(if checked { p.active } else { p.dim }),
                )
                .child(div().min_w_0().flex_1().child(label))
                .when(active, |d| {
                    d.tab_index(0)
                        .cursor_pointer()
                        .focus_visible(move |d| d.bg(p.soft))
                        .hover(move |d| d.bg(p.over))
                        .on_click(cx.listener(move |s, _, _, cx| s.toggle_choice(kind, key, cx)))
                })
                .when(!active && !self.editors.saving, |d| {
                    d.opacity(0.65).cursor_default()
                });
            if last && !locked {
                item = item.tooltip(crate::native_picker::view::hint(
                    t(
                        "至少保留一项，或关闭上方开关。",
                        "Keep at least one item or turn off the switch above.",
                    ),
                    "",
                ));
            }
            item
        };
        let mut body = div()
            .flex()
            .flex_col()
            .flex_none()
            .pb_3()
            .pl(px(24.))
            .gap_1();
        if kind == Choices::Menu {
            for (key, label) in [
                ("common", t("文件与文件夹", "Files and folders")),
                ("folders", t("文件夹", "Folders")),
                ("archives", t("压缩与解压", "Compress and extract")),
            ] {
                let mut grid = div().grid().grid_cols(2).gap_x_2().w_full();
                let mut count = 0;
                for (i, &(group, key_id, text)) in items.iter().enumerate() {
                    if group == key {
                        grid = grid.child(choice(i, key_id, text.into(), cx));
                        count += 1;
                    }
                }
                if count > 0 {
                    body = body
                        .child(note(label, p).font_weight(FontWeight::MEDIUM).px_1().pt_1())
                        .child(grid);
                }
            }
            if info["enabled"] == false {
                body = body.child(
                    note(
                        t(
                            "选择会保留，开启右键菜单后生效。",
                            "Your choices are saved and take effect when the menu is enabled.",
                        ),
                        p,
                    )
                    .px_1(),
                );
            }
        } else {
            let mut grid = div().flex().flex_wrap().w_full();
            for (i, &extension) in FORMATS.iter().enumerate() {
                grid = grid.child(choice(i, extension, format_name(extension), cx).w(px(89.)));
            }
            body = body.child(grid).child(
                note(
                    t(
                        "RAR 读取取决于 Windows 组件，加密 RAR 请使用其他工具。",
                        "RAR support depends on Windows. Use another app for encrypted RAR files.",
                    ),
                    p,
                )
                .px_1(),
            );
        }
        panel = panel.child(body);
        panel
    }

    pub(super) fn association_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let info = &self.state.shell;
        let data = &info["association"];
        let title = t("压缩包关联", "Archive associations");
        let enabled = data["enabled"] == true;
        let defaults = entries(&data["defaults"]);
        let editable = Choices::Formats.writable(info);
        let allow = editable && (!enabled || defaults.is_empty());
        let switch = self.switch(
            "archive-associations",
            title,
            enabled,
            allow.then(|| {
                Choices::Formats.change(
                    info,
                    if enabled {
                        vec![]
                    } else {
                        self.editors.formats.clone()
                    },
                )
            }),
            p,
            cx,
        );
        let hint = if enabled {
            t(
                "在 Windows 默认应用中选择青屿，双击压缩包即可浏览内容。",
                "Choose FileSkiff in Windows Default apps to browse archives with a double-click.",
            )
        } else {
            t(
                "将青屿加入所选格式的「打开方式」，保留当前默认应用。",
                "Add FileSkiff to Open with for the selected formats. Existing defaults stay unchanged.",
            )
        };
        let mut group = card(p).child(row(title, hint, "\u{e7b8}", switch, p));
        if let Some(error) = info["associationError"].as_str() {
            group = group.child(
                note(error.to_owned(), p)
                    .pl(px(28.))
                    .pb_3()
                    .text_color(p.danger),
            );
        } else if data["conflict"] == true {
            group = group.child(
                note(
                    t(
                        "关联由其他程序管理，未作更改。",
                        "Another application manages these associations. No changes were made.",
                    ),
                    p,
                )
                .pl(px(28.))
                .pb_3()
                .text_color(p.danger),
            );
        }
        if !defaults.is_empty() {
            let formats = defaults
                .iter()
                .map(|s| format_name(s))
                .collect::<Vec<_>>()
                .join(", ");
            group=group.child(note(crate::i18n::fmt!(
                "青屿已是 {formats} 的默认应用。要取消这些格式或关闭关联，请先在 Windows 中改选其他应用，然后刷新状态。",
                "FileSkiff is the default for {formats}. Before removing these formats or turning off associations, choose another app in Windows and refresh the status.";formats
            ),p).pl(px(28.)).pb_3());
        }
        if data["formats"].is_array() {
            group = group
                .child(separator(p))
                .child(self.options_editor(Choices::Formats, p, cx));
        }
        if enabled || !defaults.is_empty() || data["conflict"] == true {
            let can_open = self.can_edit();
            group = group.child(separator(p)).child(
                div().flex().justify_end().py_2().child(
                    action(
                        "windows-default-apps",
                        t("Windows 默认应用", "Windows Default apps"),
                        p,
                        false,
                    )
                    .when(can_open, |d| {
                        d.tab_index(0)
                            .cursor_pointer()
                            .focus_visible(move |d| d.bg(p.soft))
                            .on_click(
                                cx.listener(|s, _, _, cx| s.run(Some(Change::DefaultApps), cx)),
                            )
                    })
                    .when(!can_open, |d| d.opacity(0.45).cursor_default()),
                ),
            );
        }
        group
    }
}

#[cfg(test)]
mod tests {
    use super::{Choices, Editors};
    use serde_json::json;

    #[test]
    fn menu_edits_preserve_switch_and_reject_stale_selection() {
        let mut info = json!({"enabled":false,"conflict":false,"menuItems":["open"]});
        let before = Choices::Menu.snapshot(&info);
        let edit = Choices::Menu
            .request(&info, &before, vec!["preview".into()])
            .unwrap();
        assert_eq!(
            edit,
            json!({"action":"set","enabled":false,"menuItems":["preview"]})
        );
        info["menuItems"] = json!(["locate"]);
        assert!(
            Choices::Menu
                .request(&info, &before, vec!["preview".into()])
                .is_err()
        );
        for field in ["stale", "partial", "conflict"] {
            info[field] = true.into();
            assert!(!Choices::Menu.writable(&info));
            info[field] = false.into();
        }
    }

    #[test]
    fn archive_edits_do_not_change_menu_or_overwrite_default_changes() {
        let mut info = json!({"menuError":"unavailable","association":{"enabled":true,"formats":["zip"],"defaults":[],"conflict":false}});
        let before = Choices::Formats.snapshot(&info);
        let edit = Choices::Formats
            .request(&info, &before, vec!["7z".into()])
            .unwrap();
        assert_eq!(edit, json!({"action":"association","formats":["7z"]}));
        info["association"]["defaults"] = json!(["zip"]);
        assert!(Choices::Formats.request(&info, &before, vec![]).is_err());
        info["association"]["conflict"] = true.into();
        assert!(!Choices::Formats.writable(&info));
    }

    #[test]
    fn format_preferences_survive_disabling_in_current_session() {
        let mut ui = Editors::default();
        let off = json!({"association":{"enabled":false,"formats":[]}});
        ui.observe(&off);
        assert_eq!(ui.formats, ["zip", "7z"]);
        ui.observe(&json!({"association":{"enabled":true,"formats":["tar"]}}));
        ui.observe(&off);
        assert_eq!(ui.formats, ["tar"]);
    }
}
