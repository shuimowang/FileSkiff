use super::*;
include!("navigation.rs");
include!("hover_card.rs");
// ASCII-only folding leaves byte offsets into the original UTF-8 file
// name valid. Highlight actual literals, never a guessed pinyin alignment.
fn literal_hits(name: &str, term: &str) -> Vec<std::ops::Range<usize>> {
    let mut runs = Vec::new();
    let lower = name.to_ascii_lowercase();
    for word in term.split_whitespace().take(12) {
        let word = word.trim_matches('"');
        if word.is_empty() || word.len() > name.len() || word.starts_with('-') || word.contains(':')
        {
            continue;
        }
        for (at, _) in lower.match_indices(&word.to_ascii_lowercase()) {
            runs.push(at..at + word.len());
        }
    }
    runs.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<std::ops::Range<usize>> = vec![];
    for r in runs {
        if let Some(prev) = merged.last_mut()
            && prev.end >= r.start
        {
            prev.end = prev.end.max(r.end);
        } else {
            merged.push(r);
        }
    }
    merged
}
fn display_name(row: &Row, extensions: bool) -> String {
    if extensions || row.dir {
        return row.name.clone();
    }
    let name = Path::new(&row.name);
    // Always identify launchable files, even when hiding ordinary suffixes.
    if name.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "exe"
                | "scr"
                | "com"
                | "pif"
                | "bat"
                | "cmd"
                | "ps1"
                | "msi"
                | "vbs"
                | "js"
                | "lnk"
                | "url"
                | "hta"
                | "reg"
                | "cpl"
                | "wsf"
                | "msp"
                | "mst"
                | "vbe"
                | "jse"
                | "wsh"
                | "msc"
                | "dll"
                | "sys"
                | "psm1"
                | "appref-ms"
                | "msix"
                | "appx"
                | "chm"
                | "jar"
                | "py"
                | "sh"
        )
    }) {
        return row.name.clone();
    }
    name.file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or(&row.name)
        .to_owned()
}
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};

use super::appearance::{BODY, CONTROL, LINE, META};
pub(super) use super::appearance::{Palette, field};
pub(super) fn glyph(text: &'static str) -> Div {
    div()
        .font_family("Segoe Fluent Icons")
        .text_size(px(15.))
        .child(text)
}
pub(super) fn item_count(n: usize) -> String {
    if n == 1 && crate::i18n::tag() == "en" {
        return crate::i18n::fmt!("{n} 项","{n} item";n);
    }
    crate::i18n::fmt!("{n} 项","{n} items";n)
}
pub(crate) fn bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut d = n as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB"] {
        d /= 1024.;
        if d < 1024. {
            return format!("{d:.1} {unit}");
        }
    }
    format!("{n} B")
}
pub(super) fn action(
    id: &'static str,
    label: &'static str,
    p: Palette,
    primary: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .role(Role::Button)
        .aria_label(label)
        .h(px(CONTROL))
        .px_3()
        .rounded_md()
        .border_1()
        .text_size(px(BODY))
        .line_height(px(LINE))
        .when(primary, |b| b.font_weight(FontWeight::MEDIUM))
        .border_color(if primary { p.active } else { p.edge })
        .bg(if primary { p.active } else { p.field })
        .text_color(if primary { p.on_active } else { p.ink })
        .hover(move |b| {
            b.bg(if primary {
                p.active.opacity(0.84)
            } else {
                p.over
            })
        })
        .child(label)
}
/// Command tips use a separate key cap. A command with no binding gets only
/// its label. File metadata tips are independent of this preference-free UI.
pub(super) fn hint(
    label: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    hint_in(keys::Scope::Main, label, shortcut)
}
pub(super) fn hint_in(
    scope: keys::Scope,
    label: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    let shortcut = shortcut.into();
    move |w, cx| {
        let keys = keys::caption(cx, scope, &shortcut);
        fixed_hint(label.clone(), keys)(w, cx)
    }
}
pub(super) fn fixed_hint(
    label: impl Into<SharedString>,
    shortcut: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();
    let keys = shortcut.into();
    move |w, cx| {
        let label = label.clone();
        let keys = keys.clone();
        Tooltip::element(move |_, cx| {
            use gpui_component::ActiveTheme;
            let theme = cx.theme();
            div()
                .flex()
                .items_center()
                .gap_3()
                .py_1()
                .text_size(px(13.))
                .child(div().child(label.clone()))
                .when(!keys.is_empty(), |row| {
                    row.child(
                        div()
                            .flex_none()
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.muted)
                            .px_1p5()
                            .text_size(px(12.))
                            .whitespace_nowrap()
                            .child(keys.clone()),
                    )
                })
        })
        .build(w, cx)
    }
}

pub(super) fn icon_button(id: &'static str, sym: &'static str, p: Palette) -> Stateful<Div> {
    command_icon(id, sym, p, true, false)
}

/// GPUI accepts one hover and one pressed style per element. Resolve
/// destructive/disabled states here instead of stacking hover handlers.
pub(super) fn command_icon(
    id: &'static str,
    sym: &'static str,
    p: Palette,
    enabled: bool,
    danger: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .tooltip_show_delay(Duration::from_millis(350))
        .flex()
        .items_center()
        .justify_center()
        .w(px(30.))
        .h(px(CONTROL))
        .flex_shrink_0()
        .rounded_md()
        .text_color(p.dim)
        .when(!enabled, |b| b.opacity(0.44).cursor_default())
        .when(enabled, |b| {
            b.hover(move |b| {
                b.bg(p.over)
                    .text_color(if danger { p.danger } else { p.ink })
            })
            .active(move |b| {
                b.bg(p.soft)
                    .text_color(if danger { p.danger } else { p.active })
            })
        })
        .child(glyph(sym))
}

impl Browser {
    pub(super) fn filter_width(&self) -> f32 {
        if self.session.mode == Mode::Browse && self.source == "search" {
            (self.pane_width * 0.44).clamp(160., 520.)
        } else {
            190.
        }
    }
    pub(super) fn toolbar(&mut self, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let mode = self.session.mode;
        let nav = |id, icon, label: &'static str, keys: &'static str, enabled: bool| {
            command_icon(id, icon, p, enabled, false)
                .role(Role::Button)
                .aria_label(label)
                .tooltip(hint(label, keys))
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_3()
            .h(px(if mode == Mode::Browse { 40. } else { 48. }))
            .bg(p.chrome)
            .when(mode != Mode::Browse, |d| {
                d.border_b_1().border_color(p.divider)
            })
            .child(
                nav(
                    "back",
                    "\u{e72b}",
                    t("后退", "Back"),
                    "Alt+← · Backspace",
                    !self.back.is_empty() || !self.source.is_empty(),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|s, _, w, cx| {
                        cx.stop_propagation();
                        s.show_history(w, cx);
                    }),
                )
                .on_click(cx.listener(|s, _, w, cx| s.history(true, w, cx))),
            )
            .child(
                nav(
                    "forward",
                    "\u{e72a}",
                    t("前进", "Forward"),
                    "Alt+→",
                    !self.forward.is_empty(),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|s, _, w, cx| {
                        cx.stop_propagation();
                        s.show_history(w, cx);
                    }),
                )
                .on_click(cx.listener(|s, _, w, cx| s.history(false, w, cx))),
            )
            .when(
                w.viewport_size().width >= px(850.) && !self.is_shelf_panel(),
                |d| {
                    d.child(
                        nav(
                            "folder-history",
                            "\u{e70d}",
                            t("浏览记录", "Folder history"),
                            "Alt+↓",
                            !self.back.is_empty() || !self.forward.is_empty(),
                        )
                        .w(px(20.))
                        .on_click(cx.listener(|s, _, w, cx| s.show_history(w, cx))),
                    )
                },
            )
            .child(
                nav(
                    "up",
                    "\u{e74a}",
                    t("上一级", "Up"),
                    "Alt+↑",
                    !self.source.is_empty() || Path::new(&self.session.path).parent().is_some(),
                )
                .on_click(cx.listener(|s, _, w, cx| s.up(w, cx))),
            )
            .child(
                nav(
                    "refresh",
                    "\u{e72c}",
                    t("刷新", "Refresh"),
                    "F5 · Ctrl+R",
                    true,
                )
                .on_click(cx.listener(|s, _, w, cx| {
                    s.manual_refresh(w, cx);
                })),
            )
            .when(mode != Mode::Browse && self.source.is_empty(), |d| {
                d.child(
                    nav(
                        "new-folder",
                        "\u{e8f4}",
                        t("新建文件夹", "New folder"),
                        "Ctrl+Shift+N",
                        true,
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.ask_folder(w, cx))),
                )
            })
            .child(
                self.with_feedback(
                    p,
                    div()
                        .ml_1()
                        .mr_1()
                        .flex_1()
                        .min_w_0()
                        .when(mode == Mode::Browse, |d| {
                            if let Some((name, icon)) = self.virtual_location()
                                && !self.location.read(cx).focus_handle(cx).is_focused(w)
                            {
                                d.child(
                                    div()
                                        .id("virtual-location")
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .px_3()
                                        .h(px(33.))
                                        .bg(p.panel)
                                        .border_1()
                                        .border_color(p.edge)
                                        .rounded_md()
                                        .text_size(px(13.))
                                        .child(glyph(icon).text_color(p.active))
                                        .child(name)
                                        .on_click(cx.listener(|s, _, w, cx| {
                                            s.focus_input(&s.location, w, cx)
                                        })),
                                )
                            } else {
                                d.child(self.breadcrumbs(p, w, cx))
                            }
                        })
                        .when(mode != Mode::Browse, |d| {
                            if self.location.read(cx).focus_handle(cx).is_focused(w) {
                                d.child(self.address_field(p))
                            } else {
                                d.child(div().id("picker-path").role(Role::Button).aria_label(t("编辑地址","Edit address"))
                                    .flex().items_center().gap_2().px_2().h(px(CONTROL))
                                    .rounded_md().bg(p.field).border_1().border_color(p.edge)
                                    .cursor_text().hover(move|line|line.border_color(p.dim))
                                    .tooltip(hint(self.session.path.clone(),"Ctrl+L · Alt+D · F4"))
                                    .child(glyph("\u{e8b7}").text_color(p.dim))
                                    .child(div().min_w_0().flex_1().truncate().text_ellipsis_middle().child(self.session.path.clone()))
                                    .on_click(cx.listener(|s,_,w,cx|s.focus_input(&s.location,w,cx))))
                            }
                        }),
                    cx,
                ),
            )
            .when(mode == Mode::Browse, |d| {
                d.child(self.favorite_action(p, cx))
            })
            .child(
                div()
                    .w(px(self.filter_width()))
                    .id("folder-filter")
                    .tooltip(hint(Self::filter_title(&self.source), "Ctrl+K"))
                    .child(field(
                        Input::new(&self.filter).cleanable(true).prefix(
                            glyph(if self.source == "search" {
                                "\u{e721}"
                            } else {
                                "\u{e71c}"
                            })
                            .text_color(p.subtle)
                            .text_size(px(13.)),
                        ),
                        p,
                    )),
            )
            .when(self.session.recipient.is_some(), |d| {
                d.child(
                    action(
                        "system-dialog",
                        t("在系统窗口继续", "Continue in Windows"),
                        p,
                        false,
                    )
                    .gap_2()
                    .ml_1()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.dim)
                            .child(keys::label(cx, keys::Scope::Picker, "F12")),
                    )
                    .tooltip(hint_in(
                        keys::Scope::Picker,
                        t("回到原位置，可在系统窗口多选或更改格式。","Return to the original location for multiple selection or other formats."),
                        "F12",
                    ))
                    .on_click(cx.listener(|s, _, _, _| {
                        if !s.saving && !s.session.picker().closing() {
                            s.session.picker().return_to_system();
                        }
                    })),
                )
            })
    }
    pub(super) fn sidebar_view(
        &mut self,
        p: Palette,
        shelf_open: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let browse = self.session.mode == Mode::Browse;
        let mut side = div()
            .id("sidebar")
            .map(|d| {
                if self.session.mode == Mode::Browse {
                    d.flex_1().min_h_0().w_full()
                } else {
                    d.w_full()
                        .h_full()
                        .track_scroll(&self.shortcuts.rail_scroll)
                        .flex_shrink_0()
                        .border_l_1()
                        .border_color(p.edge)
                }
            })
            .flex()
            .flex_col()
            .when(browse, |bar| bar.gap_1().px_2().pt_1().pb_3())
            .when(!browse, |bar| {
                bar.px(px(6.))
                    .py(px(3.))
                    .text_size(px(appearance::PICKER_TEXT))
                    .line_height(px(appearance::PICKER_LINE))
            })
            .bg(p.panel)
            .overflow_y_scroll();
        let search_item = ("search", "\u{e721}", t("全盘搜索", "Search"));
        let shelf_item = ("shelf", "\u{e7b8}", t("暂存", "Shelf"));
        let recent_item = ("recent", "\u{e81c}", t("最近", "Recent"));
        let picker_sources = [
            search_item,
            shelf_item,
            ("downloads", "\u{e896}", t("最近下载", "Recent downloads")),
            ("tabs", "\u{e8a7}", t("已打开的文件夹", "Open folders")),
            recent_item,
        ];
        let main_sources = [
            search_item,
            recent_item,
            shelf_item,
            ("bin", "\u{e74d}", t("回收站", "Recycle Bin")),
        ];
        let sources = if browse {
            &main_sources[..]
        } else {
            &picker_sources[..]
        };
        let compact = self.session.mode == Mode::Browse && self.session.roots.is_empty();
        for &(id, icon, title) in sources {
            if compact && id != "search" || id == "downloads" && self.session.mode != Mode::File {
                continue;
            }
            let count = self.source_count(id);
            let active = self.source == id || (shelf_open && id == "shelf");
            let search = id == "search";
            let key = if search && self.session.mode == Mode::Browse {
                keys::label(cx, keys::Scope::Main, "Ctrl+F")
            } else {
                String::new()
            };
            side = side.child(
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(title)
                    .rounded_md()
                    .h(px(if browse { 32. } else { appearance::PICKER_LINK }))
                    .when(search, |v| {
                        v.bg(p.field)
                            .border_1()
                            .border_color(if active { p.active } else { p.edge })
                            .when(browse, |d| d.mb_1())
                    })
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .when(!browse, |item| item.gap(px(6.)).px_2())
                    .flex_shrink_0()
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.soft).text_color(p.active))
                    .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                    .child(
                        glyph(icon)
                            .when(!browse, |g| {
                                g.text_size(px(14.)).w(px(17.)).flex_none().text_center()
                            })
                            .text_color(match id {
                                "search" => p.active,
                                _ if active => p.active,
                                "downloads" => p.downloads,
                                "shelf" if !browse => p.warning,
                                _ => p.dim,
                            }),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .when_some(count, |v, count| {
                        v.child(
                            div()
                                .flex_none()
                                .text_size(px(META))
                                .text_color(if active { p.active } else { p.dim })
                                .child(count.to_string()),
                        )
                    })
                    .when(!key.is_empty() && key.chars().count() <= 7, |v| {
                        v.child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(p.dim)
                                .child(key),
                        )
                    })
                    .tooltip(match id {
                        "search" => hint(t("全盘搜索", "Search all drives"), "Ctrl+F"),
                        "shelf" if self.session.mode == Mode::Browse => {
                            hint(t("切换暂存栏", "Toggle shelf"), "F3")
                        }
                        "shelf" => hint(
                            t(
                                "选取暂存中的项目，不改变暂存内容。",
                                "Choose from the shelf without changing its contents.",
                            ),
                            "",
                        ),
                        "downloads" => hint(
                            t(
                                "仅列出下载目录中的文件，默认按修改时间从新到旧排列。",
                                "Files in Downloads, sorted by date modified, newest first.",
                            ),
                            "",
                        ),
                        _ => hint(title, ""),
                    })
                    .on_click(cx.listener(move |s, _, w, cx| s.browse_source(id, w, cx))),
            );
        }
        let groups = self.place_groups(cx);
        if !browse {
            side = self.with_explorer_pins(side, &groups, p, cx);
        }
        if browse || !groups.local.is_empty() {
            side = side.child(
                div()
                    .flex_shrink_0()
                    .when(browse, |d| d.mt_2().mb_1())
                    .when(!browse, |d| d.mt(px(3.)).h(px(20.)).flex().items_center())
                    .px_2()
                    .text_size(px(META))
                    .line_height(px(18.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.dim)
                    .child(t("常用位置", "Favorites")),
            );
        }
        if compact {
            side = side.child(self.quick_folders(p, shelf_open, cx));
        }
        for &i in &groups.local {
            let (title, path) = &self.sidebar[i];
            let path = path.clone();
            let active = path.eq_ignore_ascii_case(&self.session.path) && self.source.is_empty();
            let icon = self.icons.place_icon(&path, browse, cx);
            side = side.child(
                div()
                    .id(("place", i))
                    .role(Role::Button)
                    .aria_label(title.clone())
                    .map(|row| self.pin_drag(row, path.clone(), title.clone(), p, cx))
                    .map(|row| self.place_controls(row, path.clone(), cx))
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .rounded_md()
                    .when(browse, |d| d.px_3())
                    .when(!browse, |d| d.px_2().gap(px(6.)))
                    .h(px(if browse { 32. } else { appearance::PICKER_LINK }))
                    .when(active, |d| {
                        d.bg(p.soft)
                            .text_color(p.active)
                            .font_weight(FontWeight::MEDIUM)
                    })
                    .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                    .child(icon)
                    .tooltip(hint(path.clone(), ""))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(!browse, |d| d.text_ellipsis_middle())
                            .child(title.clone()),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| s.go(path.clone(), w, cx))),
            );
        }
        if browse {
            side = self.with_explorer_pins(side, &groups, p, cx);
        }
        if compact {
            side = side.child(self.drive_panel(p, cx));
        }
        side
    }
    fn heading(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let browse = self.session.mode == Mode::Browse;
        let recent = self.source == "recent";
        let cols = DetailColumns::for_view(self.pane_width, browse, recent);
        let mut header = div()
            .h(px(if browse { 30. } else { 35. }))
            .flex()
            .items_center()
            .flex_shrink_0()
            .px_2()
            .when(browse, |d| d.pl(px(10.)))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .text_size(px(META))
            .line_height(px(18.))
            .text_color(p.dim);
        if self.session.mode == Mode::File {
            let grid = self.tile_edge > 0;
            let (icon, title) = if grid {
                ("\u{e9d2}", t("详细信息", "Details"))
            } else {
                ("\u{e91b}", t("大图标", "Large icons"))
            };
            header = header.child(
                icon_button("picker-layout", icon, p)
                    .role(Role::Button)
                    .aria_label(title)
                    .size(px(26.))
                    .tooltip(fixed_hint(title, ""))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.change_view(if grid { 0 } else { 96 }, cx);
                        s.focus.focus(w, cx);
                    })),
            );
        }
        for (idx, (sort, title, width)) in [
            (Sort::Name, t("名称", "Name"), 0.),
            (
                Sort::Time,
                if recent {
                    t("访问时间", "Last opened")
                } else if browse {
                    t("修改日期", "Date modified")
                } else {
                    t("修改时间", "Modified")
                },
                cols.modified,
            ),
            (Sort::Type, t("类型", "Type"), cols.kind),
            (Sort::Size, t("大小", "Size"), cols.size),
        ]
        .into_iter()
        .enumerate()
        {
            if sort != Sort::Name && width == 0. {
                continue;
            }
            let search = self.source == "search";
            let (active, descending) = if recent {
                (self.recent.order.0 == sort, self.recent.order.1)
            } else if search {
                self.search
                    .query
                    .order
                    .map_or((false, false), |(key, desc)| (sort == key, desc))
            } else if self.is_shelf_panel() && sort == Sort::Name && !self.shelf_name_order {
                (false, false)
            } else {
                (sort == self.sort, self.reverse)
            };
            header = header.child(
                div()
                    .id(("column", idx))
                    .flex()
                    .items_center()
                    .gap_1()
                    .h_full()
                    .px_2()
                    .when(width == 0., |d| d.flex_1().min_w_0())
                    .when(width != 0., |d| d.w(px(width)).flex_shrink_0())
                    .when(browse && width != 0., |d| {
                        // Inset rules don't consume column width. Keep the label
                        // and its data on exactly the same left edge.
                        d.relative().child(
                            div()
                                .absolute()
                                .left_0()
                                .top_2()
                                .bottom_2()
                                .w(px(1.))
                                .bg(p.edge),
                        )
                    })
                    .when(sort == Sort::Size, |d| d.justify_end())
                    .cursor_pointer()
                    .hover(move |d| {
                        d.bg(p.over)
                            .text_color(if active { p.active } else { p.ink })
                    })
                    .when(active, |d| d.text_color(p.active))
                    .child(div().min_w_0().truncate().child(title))
                    .when(active, |d| {
                        d.child(
                            glyph(if descending { "\u{e70d}" } else { "\u{e70e}" })
                                .text_size(px(10.)),
                        )
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        if recent {
                            s.recent.order = (
                                sort,
                                if active {
                                    !descending
                                } else {
                                    sort == Sort::Time
                                },
                            );
                            s.keep_row_positions(|s| {
                                let value = s.filter.read(cx).value();
                                s.recent.arrange(&s.rows, &mut s.shown, value.as_ref());
                            });
                            cx.notify();
                            return;
                        }
                        if search {
                            s.search.query.order = Some((
                                sort,
                                if active {
                                    !descending
                                } else {
                                    matches!(sort, Sort::Time | Sort::Size)
                                },
                            ));
                            s.sort_results(w, cx);
                            return;
                        }
                        if s.is_shelf_panel() && sort == Sort::Name {
                            s.shelf_name_order = true;
                        }
                        s.reverse = if active {
                            !s.reverse
                        } else {
                            matches!(sort, Sort::Time | Sort::Size)
                        };
                        s.user_selection(cx);
                        s.jump.clear();
                        s.sort = sort;
                        s.keep_row_positions(|s| {
                            s.shown.sort_unstable();
                            s.order();
                        });
                        if let Some(pos) = s.focus_only.or(s.cursor) {
                            s.scroll
                                .scroll_to_item(pos / s.columns(), ScrollStrategy::Nearest);
                        }
                        cx.notify();
                    })),
            );
        }
        header
    }
    pub(super) fn list_view(&mut self, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let mut body = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .flex()
            .flex_col();
        let mut location_warning = None;
        if self.source == "search" {
            let roots = self.search_roots(cx);
            location_warning = self.search.query.location_warning(
                &roots,
                &self.session.path,
                !self.session.roots.is_empty(),
            );
            body = if self.session.mode == Mode::Browse {
                body.relative()
                    .child(self.search_measure(filters::SearchRegion::Viewport, cx))
                    .child(self.search_controls(&roots, location_warning, p, w, cx))
            } else {
                body.child(self.picker_search_controls(&roots, p, cx))
            };
            if self.search.change.pending() && !self.busy {
                body = body.child(self.search_change_notice(p, cx));
            }
        } else if self.is_shelf_panel() {
            body = body.child(self.shelf_header(p, cx));
            if self.rows.is_empty() && !self.busy && self.error.is_empty() {
                return body.child(self.shelf_empty(p));
            }
        } else if self.source == "recent" {
            body = body.child(self.recent_bar(p, cx));
        } else if !self.source.is_empty() {
            let title = match self.source.as_str() {
                "tabs" => t("已打开的文件夹", "Open folders"),
                "shelf" => t("暂存", "Shelf"),
                "downloads" => t("最近下载", "Recent downloads"),
                _ => t("常用位置", "Favorites"),
            };
            body = body.child(
                div()
                    .px_4()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_shrink_0()
                    .h(px(35.))
                    .bg(p.soft)
                    .text_color(p.active)
                    .child(title)
                    .child(
                        icon_button("close-source", "\u{e711}", p)
                            .tooltip(hint(t("后退", "Back"), "Alt+←"))
                            .on_click(cx.listener(|s, _, w, cx| s.history(true, w, cx))),
                    ),
            );
        }
        body = body.child(self.heading(p, cx));
        if self.shown.is_empty() {
            self.sizes.suspend();
            if !self.busy
                && self.error.is_empty()
                && let Some(hint) = self.folder_filter_hint(cx)
            {
                return body.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .px_3()
                        .text_center()
                        .text_color(p.dim)
                        .child(hint),
                );
            }
            let text = if self.busy {
                t("加载中…", "Loading…")
            } else if !self.error.is_empty() {
                ""
            } else if self.source == "downloads" && self.rows.is_empty() {
                t(
                    "下载目录中没有符合条件的文件。",
                    "No matching files in Downloads.",
                )
            } else if self.source == "shelf" && self.rows.is_empty() {
                t(
                    "暂存中没有可用的匹配项目。",
                    "No usable items on the shelf match this filter.",
                )
            } else if self.source == "recent" && self.rows.is_empty() {
                t("还没有最近访问的项目", "No recent items")
            } else if let Some(message) = location_warning {
                message
            } else if self.source == "search"
                && (self.session.mode == Mode::Browse || self.search.page.active)
            {
                self.search_empty_label()
            } else if self.source == "search" && self.filter.read(cx).value().is_empty() {
                t("搜索文件名", "Search file names")
            } else if self.source.is_empty() && self.omitted > 0 && self.rows.is_empty() {
                t("有项目无法列出。", "Some items could not be listed.")
            } else if self.source.is_empty()
                && self.session.mode == Mode::Folder
                && self.filter.read(cx).value().is_empty()
            {
                t(
                    "没有子文件夹。可直接选择当前文件夹。",
                    "No subfolders. You can select the current folder.",
                )
            } else if self.session.mode == Mode::Browse
                && self.source.is_empty()
                && self.rows.is_empty()
                && self.filter.read(cx).value().is_empty()
            {
                t("此文件夹为空。", "This folder is empty.")
            } else {
                t("没有符合条件的项目", "No matching items")
            };
            return body.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .px_3()
                    .text_center()
                    .text_color(p.dim)
                    .flex_col().gap_3()
                    .child(text)
                    .when(self.session.mode!=Mode::Browse && !self.busy && self.source.is_empty()
                        && self.error.is_empty() && self.picker_hidden_count()==0 && !self.filter.read(cx).value().trim().is_empty(),
                        |d| {
                            let term=self.filter.read(cx).value().trim().to_owned();
                            let label=crate::i18n::fmt!("在全盘搜索「{term}」","Search all drives for “{term}”";term);
                            d.child(div().id("expand-folder-search").role(Role::Button).aria_label(label.clone())
                                .text_color(p.active).cursor_pointer().hover(move|b|b.bg(p.soft))
                                .rounded_md().px_3().h(px(CONTROL)).flex().items_center().gap_2().max_w(relative(0.94))
                                .tooltip(hint(label.clone(),"Ctrl+F"))
                                .child(glyph("\u{e721}"))
                                .child(div().min_w_0().truncate().text_ellipsis_middle().child(label))
                                .on_click(cx.listener(|s,_,w,cx|s.browse_source("search",w,cx))))
                        }),
            );
        }
        if self.tile_edge > 0 && matches!(self.session.mode, Mode::Browse | Mode::File) {
            self.schedule_sizes(0..0, cx);
            return body.child(self.grid_view(p, cx));
        }
        let list = uniform_list(
            "rows",
            self.shown.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, window, cx| {
                let browse = s.session.mode == Mode::Browse;
                let thumbnails = s.session.mode == Mode::File;
                if thumbnails {
                    s.tiles.begin_frame();
                }
                let recent = s.source == "recent";
                let cols = DetailColumns::for_view(s.pane_width, browse, recent);
                let height = s.detail_row_height();
                s.size_viewport(
                    if cols.size > 0. { range.clone() } else { 0..0 },
                    window,
                    cx,
                );
                range
                    .map(|i| {
                        let idx = s.shown[i];
                        let row = &s.rows[idx];
                        let selected = s.selected.contains(&idx);
                        let icon = if thumbnails {
                            s.tiles.preview(row, appearance::PICKER_THUMB, cx)
                        } else {
                            None
                        }
                        .unwrap_or_else(|| s.icons.row(row, icons::SIDE, cx));
                        let multi = !s.source.is_empty() && s.source != "downloads";
                        let label = div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().child({
                                let name = display_name(
                                    row,
                                    s.session.mode != Mode::Browse || s.session.options.extensions,
                                );
                                if s.source == "search" && s.session.mode == Mode::Browse {
                                    let hits =
                                        literal_hits(&name, s.filter.read(cx).value().as_ref());
                                    let style = HighlightStyle {
                                        color: Some(p.active),
                                        font_weight: Some(FontWeight::BOLD),
                                        ..Default::default()
                                    };
                                    StyledText::new(name)
                                        .with_highlights(hits.into_iter().map(|r| (r, style)))
                                        .into_any_element()
                                } else {
                                    name.into_any_element()
                                }
                            }))
                            .when(multi, |d| {
                                let place = Path::new(&row.path)
                                    .parent()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_default();
                                d.child(
                                    div()
                                        .truncate()
                                        .text_ellipsis_middle()
                                        .text_size(px(11.))
                                        .text_color(p.dim)
                                        .child(place),
                                )
                            });
                        let size = if recent {
                            String::new()
                        } else if row.dir {
                            s.folder_reading(idx)
                                .map(folder_sizes::Reading::label)
                                .unwrap_or_default()
                        } else {
                            bytes(row.bytes)
                        };
                        // A virtual row number is reused on page turns and
                        // index refresh. Bind hover/drag state to the file.
                        let full_path = SharedString::from(row.path.clone());
                        let item = div()
                            .id(full_path.clone())
                            .when(s.session.options.tips, |d| {
                                d.tooltip(HoverCard::builder(
                                    row,
                                    p,
                                    &s.session,
                                    s.folder_reading(idx),
                                ))
                            })
                            .w_full()
                            .flex()
                            .items_center()
                            .h(px(height))
                            .text_size(px(if browse {
                                BODY
                            } else {
                                appearance::PICKER_TEXT
                            }))
                            .line_height(px(if browse { 18. } else { appearance::PICKER_LINE }))
                            .px_2()
                            .when(browse, |d| d.pl(px(10.)))
                            .when(s.focus_only == Some(i), |d| {
                                d.relative().child(
                                    div().absolute().inset_0().border_1().border_color(p.active),
                                )
                            })
                            .when(selected, |d| d.bg(p.selected))
                            .hover(move |d| d.bg(if selected { p.selected } else { p.over }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .min_w_0()
                                    .flex_1()
                                    .gap_2()
                                    .px_2()
                                    .child(if thumbnails {
                                        div()
                                            .w(px(appearance::PICKER_THUMB))
                                            .flex_none()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(icon)
                                            .into_any_element()
                                    } else {
                                        icon
                                    })
                                    .child(label),
                            )
                            .when(cols.modified > 0., |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .flex_shrink_0()
                                        .w(px(cols.modified))
                                        .truncate()
                                        .when(browse, |d| {
                                            d.font_family("Segoe UI").text_size(px(12.))
                                        })
                                        .text_color(p.dim)
                                        .child(cols.timestamp(if recent {
                                            s.recent.timestamp(row)
                                        } else {
                                            row.modified
                                        })),
                                )
                            })
                            .when(cols.kind > 0., |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .flex_shrink_0()
                                        .w(px(cols.kind))
                                        .text_size(px(12.))
                                        .text_color(p.dim)
                                        .truncate()
                                        .child(type_name(row)),
                                )
                            })
                            .when(cols.size > 0., |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .w(px(cols.size))
                                        .flex_shrink_0()
                                        .truncate()
                                        .when(browse, |d| {
                                            d.font_family("Segoe UI").text_size(px(12.))
                                        })
                                        .text_right()
                                        .text_color(p.dim)
                                        .child(size),
                                )
                            });
                        s.interactive_item(item, i, cx)
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        body.child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .children(self.resize_anchor())
                .child(list)
                .child(Scrollbar::vertical(&self.scroll).viewport_from_layout()),
        )
    }

    fn interactive_item(
        &self,
        item: Stateful<Div>,
        i: usize,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let s = self;
        let item = item
            .when(s.session.mode == Mode::Browse, |d| {
                d.on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, e: &MouseDownEvent, w, cx| {
                        cx.stop_propagation();
                        cx.emit(PaneEvent::Activate);
                        this.open_context(Some(i), e.position, w, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(row) = this.shown.get(i).and_then(|id| this.rows.get(*id))
                            && row.dir
                        {
                            cx.emit(PaneEvent::OpenTab(row.path.clone()));
                        }
                    }),
                )
            })
            .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                cx.stop_propagation();
                let m = ev.modifiers();
                if ev.click_count() >= 2 {
                    if this.session.mode == Mode::Browse && m.alt {
                        this.item_properties(i, w, cx);
                    } else if this.session.mode == Mode::Browse
                        && m.control
                        && let Some(dir) = this
                            .shown
                            .get(i)
                            .and_then(|idx| this.rows.get(*idx))
                            .filter(|row| row.dir)
                    {
                        cx.emit(PaneEvent::OpenTab(dir.path.clone()));
                    } else {
                        this.open_item(i, w, cx);
                    }
                } else {
                    if this.session.mode == Mode::Browse {
                        cx.emit(PaneEvent::Activate);
                    }
                    this.select(i, m.control, m.shift, w, cx);
                }
            }));
        if s.session.mode == Mode::Browse {
            s.row(item, i, cx)
        } else {
            item
        }
    }

    fn grid_view(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let cols = self.columns();
        let edge = self.tile_edge as f32;
        let compact = edge <= 20.;
        let height = self.requested_height();
        let list = uniform_list(
            "icon-rows",
            self.shown.len().div_ceil(cols),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                s.tiles.begin_frame();
                range
                    .map(|n| {
                        let start = n * cols;
                        let end = (start + cols).min(s.shown.len());
                        let mut line = div().w_full().flex().h(px(height)).px_1().py_1();
                        for i in start..end {
                            let idx = s.shown[i];
                            let row = &s.rows[idx];
                            let image = if compact {
                                s.icons.row(row, edge, cx)
                            } else {
                                s.tiles
                                    .preview(row, edge, cx)
                                    .unwrap_or_else(|| s.icons.row(row, edge.min(64.), cx))
                            };
                            let selected = s.selected.contains(&idx);
                            let title = display_name(
                                row,
                                s.session.mode != Mode::Browse || s.session.options.extensions,
                            );
                            let tip = SharedString::from(row.path.clone());
                            let item = div()
                                .id(tip.clone())
                                .flex()
                                .when(!compact, |v| v.flex_col().justify_center())
                                .items_center()
                                .w(relative(1.0 / cols as f32))
                                .h_full()
                                .rounded_md()
                                .px_1()
                                .gap_1()
                                .border_1()
                                .border_color(if s.focus_only == Some(i) {
                                    p.active
                                } else if selected {
                                    p.active.opacity(0.65)
                                } else {
                                    transparent_black()
                                })
                                .when(selected, |d| d.bg(p.selected))
                                .hover(move |d| d.bg(if selected { p.selected } else { p.over }))
                                .when(s.session.options.tips, |d| {
                                    d.tooltip(HoverCard::builder(
                                        row,
                                        p,
                                        &s.session,
                                        s.folder_reading(idx),
                                    ))
                                })
                                .child(
                                    div()
                                        .h(px(edge))
                                        .when(!compact, |v| v.w_full())
                                        .when(compact, |v| v.w(px(edge + 6.)).flex_none())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(image),
                                )
                                .child(
                                    div()
                                        .when(compact, |v| v.flex_1().min_w_0())
                                        .when(!compact, |v| v.w_full().text_center())
                                        .truncate()
                                        .when(s.session.mode == Mode::File, |d| {
                                            d.text_ellipsis_middle()
                                        })
                                        .text_size(px(if s.session.mode == Mode::Browse {
                                            BODY
                                        } else {
                                            appearance::PICKER_TEXT
                                        }))
                                        .child(title),
                                );
                            line = line.child(s.interactive_item(item, i, cx));
                        }
                        line
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .w_full();
        div()
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .children(self.resize_anchor())
            .child(list)
            .child(Scrollbar::vertical(&self.scroll).viewport_from_layout())
    }

    fn layouts(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut strip = div().flex().items_center().gap_1().flex_shrink_0();
        for (id, edge, symbol, title) in [
            ("details", 0, "\u{e9d2}", t("详细信息", "Details")),
            ("list", 20, "\u{e8fd}", t("列表", "List")),
            ("small", 16, "\u{f0e2}", t("小图标", "Small icons")),
            ("medium", 56, "\u{eca5}", t("中图标", "Medium icons")),
            ("large", 96, "\u{e91b}", t("大图标", "Large icons")),
        ] {
            let active = self.tile_edge == edge;
            strip = strip.child(
                icon_button(id, symbol, p)
                    .role(Role::Button)
                    .aria_label(title)
                    .size(px(24.))
                    .when(active, |d| d.text_color(p.active).bg(p.soft))
                    .tooltip(hint(
                        format!(
                            "{} · {} {}",
                            title,
                            t("切换视图", "Change view"),
                            t("（Ctrl+滚轮切换视图）", "(Ctrl+wheel to change view)")
                        ),
                        "F7",
                    ))
                    .on_click(cx.listener(move |s, _, _, cx| s.change_view(edge, cx))),
            );
        }
        strip
    }
    fn footer(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mode = self.session.mode;
        let mut bottom = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .flex_shrink_0()
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.divider);
        let mismatch = t(
            "文件类型不符合当前筛选条件。",
            "The file type does not match the current filter.",
        );
        let bad_path = t("文件路径无效。", "Invalid file path.");
        if !self.error.is_empty()
            && (mode == Mode::Browse || (self.error != mismatch && self.error != bad_path))
        {
            bottom = bottom.child(
                div()
                    .id("picker-error")
                    .text_color(p.danger)
                    .truncate()
                    .text_ellipsis_middle()
                    .tooltip(fixed_hint(self.error.clone(), ""))
                    .child(self.error.clone()),
            );
        }
        if self.omitted > 0 && self.source.is_empty() && !self.busy && self.error.is_empty() {
            bottom = bottom.child(div().text_color(p.dim).truncate().child(crate::i18n::fmt!(
                "已列出 {} 项，另有 {} 项无法读取。",
                "Listed {} items. {} others could not be read.",
                self.rows.len(),
                self.omitted
            )));
        }
        if mode == Mode::Browse {
            bottom = bottom.py_1().px_3().min_h(px(30.)).justify_center();
            let detail = if self.selected.len() > 1 {
                self.selection_size()
            } else {
                self.at()
                    .map(|r| {
                        if self.pane_width < 610. {
                            r.name.clone()
                        } else {
                            r.path.clone()
                        }
                    })
                    .unwrap_or_default()
            };
            return bottom.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .child(if self.selected.is_empty() {
                        item_count(self.shown.len())
                    } else {
                        format!("{}  /  {}", self.selected.len(), self.shown.len())
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_ellipsis_middle()
                            .child(detail),
                    )
                    .when(self.pane_width > 550., |d| d.child(keys::preview_label(cx)))
                    .child(self.layouts(p, cx)),
            );
        }
        let info = &self.session.config;
        let dialog = info["returnToDialog"] == true;
        let folder = mode == Mode::Folder;
        let upload_folder = folder && info["directoryUpload"] == true;
        let dir = self.active_dir().is_some() && !folder;
        let label = if dir {
            t("打开", "Open")
        } else if upload_folder {
            if !self.typed && self.picker_selected_count() == 0 {
                t("上传当前文件夹", "Upload current folder")
            } else {
                t("上传所选文件夹", "Upload selected folder")
            }
        } else if folder && !self.typed {
            if self.picker_selected_count() > 0 {
                t("选择此子文件夹", "Select subfolder")
            } else {
                t("选择当前文件夹", "Select current folder")
            }
        } else if self.batch.len() > 0 {
            if self.picker_selected_count() > 0
                || (self.typed && !self.name.read(cx).value().trim().is_empty())
            {
                t("加入并打开", "Add and open")
            } else {
                t("打开清单", "Open selection")
            }
        } else if self.session.recipient.is_some() {
            match mode {
                Mode::Save => t("保存", "Save"),
                Mode::Folder => t("选择文件夹", "Select folder"),
                _ => t("打开", "Open"),
            }
        } else if dialog {
            t("填入原窗口", "Fill original dialog")
        } else {
            mode.title()
        };
        let filter = info["filter"]
            .as_str()
            .filter(|f| *f != "*.*")
            .unwrap_or(t("所有文件", "All files"));
        let mut row = div()
            .flex()
            .items_center()
            .gap_3()
            .child(if folder {
                t("文件夹", "Folder")
            } else {
                t("文件名", "File name")
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(field(Input::new(&self.name), p)),
            )
            .when(!folder, |d| {
                d.child(
                    div()
                        .id("picker-formats")
                        .role(Role::Button)
                        .aria_label(filter.to_owned())
                        .aria_expanded(self.chooser.formats)
                        .flex()
                        .items_center()
                        .gap_1()
                        .h(px(CONTROL))
                        .px_2()
                        .rounded_md()
                        .max_w(px(144.))
                        .cursor_pointer()
                        .text_color(p.dim)
                        .hover(move |line| line.bg(p.soft).text_color(p.active))
                        .tooltip(fixed_hint(filter.to_owned(), ""))
                        .child(div().min_w_0().truncate().child(filter.to_owned()))
                        .child(
                            glyph(if self.chooser.formats {
                                "\u{e70e}"
                            } else {
                                "\u{e70d}"
                            })
                            .text_size(px(10.)),
                        )
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.chooser.formats = !s.chooser.formats;
                            cx.notify();
                        })),
                )
            });
        let editing = self.typed || (mode == Mode::Save && self.picker_selected_count() == 0);
        let typed = editing.then(|| self.typed_paths(cx));
        let invalid = typed.as_ref().is_some_and(|p| p.is_err())
            && !self.name.read(cx).value().trim().is_empty();
        let entries = typed
            .as_ref()
            .and_then(|v| v.as_deref().ok())
            .unwrap_or_default();
        let mut path = if editing {
            entries.first().cloned().unwrap_or_default()
        } else {
            self.picker_first_path()
                .map(str::to_owned)
                .unwrap_or_else(|| self.session.path.clone())
        };
        if mode == Mode::Save
            && !dir
            && !path.is_empty()
            && let Some(ext) = self
                .session
                .picker
                .as_ref()
                .and_then(|picker| picker.save_suffix(Path::new(&path)))
        {
            path.push_str(ext);
        }
        let missing = (self.typed || mode == Mode::Save) && path.is_empty()
            || (!self.typed
                && self.picker_selected_count() == 0
                && (mode == Mode::File || (folder && !self.source.is_empty())));
        let valid_type = dir
            || folder
            || missing
            || self.session.picker.as_ref().is_none_or(|picker| {
                picker.matches(&path) && entries.iter().skip(1).all(|p| picker.matches(p))
            });
        let count = if editing {
            entries.len()
        } else {
            self.picker_selected_count()
        };
        if count > 1 {
            path = format!("{} {}", count, t("项", "items"));
        } else if self.batch.len() > 0 && count == 0 {
            let n = self.batch.len();
            path = crate::i18n::fmt!("将打开清单中的 {n} 个文件","Open {n} files from this selection";n);
        }
        let can_add =
            !missing && !invalid && valid_type && !dir && !self.saving && !self.address.checking();
        let ready = (!missing || self.batch.len() > 0)
            && !invalid
            && valid_type
            && !self.saving
            && !self.address.checking();
        if self.multiple_files() {
            bottom = bottom.child(self.batch_bar(can_add, p, cx));
        }
        if !folder && self.chooser.formats {
            bottom = bottom.child(
                div()
                    .id("full-picker-formats")
                    .max_h(px(78.))
                    .overflow_y_scroll()
                    .text_size(px(12.))
                    .text_color(p.dim)
                    .child(filter.replace(';', "   ")),
            );
        }
        let hidden = self.picker_hidden_count();
        if hidden > 0 {
            let selection = crate::i18n::fmt!("已选 {count} 项，隐藏 {hidden} 项","{count} selected, {hidden} hidden";count,hidden);
            let paths = self
                .picker_hidden_paths()
                .take(5)
                .collect::<Vec<_>>()
                .join("\n");
            let clear = t("移除隐藏项", "Deselect hidden");
            bottom = bottom.child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .text_size(px(12.))
                    .child(
                        div()
                            .id("picker-hidden-count")
                            .text_color(p.warning)
                            .tooltip(fixed_hint(paths, ""))
                            .child(selection),
                    )
                    .child(
                        div()
                            .id("picker-hidden-clear")
                            .role(Role::Button)
                            .aria_label(clear)
                            .text_color(p.active)
                            .cursor_pointer()
                            .child(clear)
                            .on_click(cx.listener(|s, _, w, cx| {
                                if !s.saving {
                                    s.clear_hidden_picker_selection(w, cx)
                                }
                            })),
                    ),
            );
        }
        row = row
            .child(
                action("accept", label, p, true)
                    .tooltip(fixed_hint(label, "Enter"))
                    .when(!ready, |b| b.opacity(0.45))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if ready {
                            s.accept(w, cx);
                        }
                    })),
            )
            .child(
                action("cancel", t("取消", "Cancel"), p, false)
                    .tooltip(hint(t("取消", "Cancel"), "Esc"))
                    .on_click(cx.listener(|s, _, _, _| s.session.picker().close_request())),
            );
        let tip = if invalid {
            bad_path.to_owned()
        } else if !valid_type {
            mismatch.to_owned()
        } else if self.error == bad_path || self.error == mismatch {
            self.error.clone()
        } else if let Some(app) = &self.session.recipient {
            if upload_folder {
                crate::i18n::fmt!("交给 {app} 上传文件夹内的文件","Send files in this folder to {app} for upload";app)
            } else if mode == Mode::File && !self.multiple_files() {
                crate::i18n::fmt!("交给 {app}  ·  单选","Send to {app}  ·  Single file";app)
            } else if mode == Mode::File {
                crate::i18n::fmt!("交给 {app}  ·  可多选","Send to {app}  ·  Multiple files";app)
            } else {
                crate::i18n::fmt!("交给 {app}", "Send to {app}"; app)
            }
        } else if dialog {
            t("请在原窗口确认。", "Confirm in the original window.").to_owned()
        } else {
            keys::preview_label(cx)
        };
        bottom.child(row).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(12.))
                .text_color(p.dim)
                .child(glyph("\u{e8b7}").text_color(p.active))
                .child(
                    div()
                        .id("picker-target")
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_ellipsis_middle()
                        .child(path.clone())
                        .when(count < 2 && !path.is_empty(), |line| {
                            line.tooltip(fixed_hint(path, ""))
                        }),
                )
                .child(
                    div()
                        .max_w(px(390.))
                        .truncate()
                        .when(self.session.recipient.is_some(), |d| d.text_color(p.active))
                        .when(
                            invalid
                                || !valid_type
                                || self.error == bad_path
                                || self.error == mismatch,
                            |d| d.text_color(p.danger),
                        )
                        .child(tip),
                )
                .when(self.session.recipient.is_some(), |d| {
                    let here = t("在系统窗口继续此目录", "Continue here in Windows");
                    let target = self.handoff_target(cx);
                    let available = target.is_some();
                    let help = target
                        .map(|(path, name)| {
                            name.map_or_else(
                                || path.clone(),
                                |n| Path::new(&path).join(n).display().to_string(),
                            )
                        })
                        .unwrap_or_else(|| {
                            t(
                                "请先打开具体目录或检查文件名。",
                                "Open a folder or check the file name first.",
                            )
                            .into()
                        });
                    d.child(
                        div()
                            .id("continue-current-folder")
                            .role(Role::Button)
                            .aria_label(here)
                            .flex_shrink_0()
                            .text_color(if available { p.active } else { p.subtle })
                            .when(available, |b| b.cursor_pointer().hover(|h| h.underline()))
                            .tooltip(hint_in(keys::Scope::Picker, help, "F11"))
                            .child(here)
                            .on_click(cx.listener(|s, _, _, cx| s.handoff_here(cx))),
                    )
                }),
        )
    }
}
impl Render for Browser {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Readiness of the actual file list is distinct from an active,
        // interactive frame. Publish only a PID on our own window, once.
        if !self.busy
            && self.error.is_empty()
            && self
                .session
                .picker
                .as_ref()
                .is_some_and(|p| p.first_listing())
        {
            w.on_next_frame(|w, _| {
                if let Some(hwnd) = placement::hwnd(w) {
                    unsafe {
                        windows_sys::Win32::UI::WindowsAndMessaging::SetPropW(
                            hwnd as _,
                            windows_sys::core::w!("FileSkiff.Picker.Content.1"),
                            std::process::id() as usize as _,
                        );
                    }
                }
            });
        }
        let p = Palette::new(self.session.dark);
        let content = div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.ink)
            .font(appearance::interface_font())
            .text_size(px(BODY))
            .line_height(px(LINE))
            .track_focus(&self.focus)
            .when(self.session.mode != Mode::Browse, |d| {
                let width = f32::from(w.viewport_size().width);
                let rail = appearance::picker_rail(width);
                self.pane_width = (width - rail).max(1.);
                d.capture_key_down(cx.listener(Self::keyboard))
                    .capture_any_mouse_down(cx.listener(Self::mouse_history))
                    .child(self.toolbar(p, w, cx))
                    .when_some(self.choice_row(p, cx), |d, row| d.child(row))
                    .when_some(self.save_places_row(p, cx), |d, row| d.child(row))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(self.picker_file_area(p, w, cx))
                            .child(
                                div()
                                    .relative()
                                    .flex_none()
                                    .h_full()
                                    .w(px(rail))
                                    .child(self.sidebar_view(p, false, cx))
                                    .child(
                                        Scrollbar::vertical(&self.shortcuts.rail_scroll)
                                            .viewport_from_layout(),
                                    ),
                            ),
                    )
            })
            .when(
                self.session.mode == Mode::Browse && self.source == "bin",
                |d| d.child(self.bin_view(p, cx)),
            )
            .when(
                self.session.mode == Mode::Browse && self.source != "bin",
                |d| {
                    let area = div()
                        .id("pane-body")
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .relative()
                        .capture_any_mouse_down(
                            cx.listener(|s, e, w, cx| s.marquee_begin(e, w, cx)),
                        )
                        .child(self.list_view(p, w, cx))
                        .child(self.view_wheel(cx))
                        .when_some(self.marquee_layer(p, cx), |d, layer| d.child(layer))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|s, e: &MouseDownEvent, w, cx| {
                                cx.emit(PaneEvent::Activate);
                                s.open_context(None, e.position, w, cx);
                            }),
                        )
                        .on_click(cx.listener(|s, _, w, cx| {
                            cx.emit(PaneEvent::Activate);
                            if !s.ops.modal() && s.marquee.is_none() {
                                s.user_selection(cx);
                                s.clear_selection(w, cx);
                                s.focus.focus(w, cx);
                                cx.notify();
                            }
                        }));
                    d.child(self.drop_area(area, None, cx))
                },
            )
            .when(self.source != "bin", |d| d.child(self.footer(p, cx)));
        if self.session.mode == Mode::Browse {
            return content;
        }
        self.with_modals(content, p, cx)
    }
}

impl Browser {
    pub(super) fn with_modals(&mut self, content: Div, p: Palette, cx: &mut Context<Self>) -> Div {
        if let Some(menu) = self.history_popup(p, cx) {
            return content.child(menu);
        }
        if self.creating {
            return content.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000075))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .p_5()
                            .gap_4()
                            .w(px(400.))
                            .rounded_lg()
                            .bg(p.bg)
                            .child(t("新建文件夹", "New folder"))
                            .child(field(Input::new(&self.folder_input), p))
                            .when(!self.error.is_empty(), |d| {
                                d.child(div().text_color(p.danger).child(self.error.clone()))
                            })
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        action("dismiss", t("取消", "Cancel"), p, false).on_click(
                                            cx.listener(|s, _, w, cx| {
                                                if !s.saving {
                                                    s.cancel_folder(w, cx);
                                                }
                                            }),
                                        ),
                                    )
                                    .child(
                                        action("create", t("创建", "Create"), p, true).on_click(
                                            cx.listener(|s, _, w, cx| s.make_folder(w, cx)),
                                        ),
                                    ),
                            ),
                    ),
            );
        }
        if let Some(prompt) = &self.overwrite {
            let changed = prompt["changed"] == true;
            let path = prompt["confirmOverwrite"].as_str().unwrap_or_default();
            let size = bytes(prompt["size"].as_u64().unwrap_or(0));
            let modified =
                super::data::format_time(prompt["modified"].as_u64().unwrap_or_default(), true);
            content.child(
                div()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x00000075))
                    .flex()
                    .items_center()
                    .justify_center()
                    .occlude()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .p_5()
                            .gap_4()
                            .w(px(410.))
                            .max_w(relative(0.96))
                            .rounded_lg()
                            .bg(p.bg)
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if changed { p.warning } else { p.ink })
                                    .child(if changed {
                                        t(
                                            "文件已更改。仍要替换吗？",
                                            "The file changed. Replace it anyway?",
                                        )
                                    } else {
                                        t(
                                            "同名文件已存在，是否替换？",
                                            "Replace the existing file?",
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id("replace-path")
                                    .truncate()
                                    .text_ellipsis_middle()
                                    .child(path.to_owned())
                                    .tooltip(fixed_hint(path.to_owned(), "")),
                            )
                            .child(div().text_color(p.dim).text_size(px(META)).child(format!(
                                "{size}   ·   {}  {modified}",
                                t("修改时间", "Modified")
                            )))
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(action("keep", t("取消", "Cancel"), p, false).on_click(
                                        cx.listener(|s, _, _, cx| {
                                            s.overwrite = None;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(
                                        action("replace", t("替换", "Replace"), p, true)
                                            .on_click(cx.listener(|s, _, w, cx| s.accept(w, cx))),
                                    ),
                            ),
                    ),
            )
        } else {
            content
        }
    }
}

include!("details.rs");

#[cfg(test)]
mod drive_tests {
    use super::{Space, files};

    #[test]
    fn keep_volume_redraws_at_display_precision() {
        let space = |available, total| Space::from_volume(files::DriveSpace { available, total });
        let gb = 1024u64.pow(3);
        assert!(space(0, 0).is_none());
        assert!(space(gb, 2 * gb) == space(gb + 40, 2 * gb));
        assert!(space(gb, 2 * gb) != space(gb, 4 * gb));
        assert_eq!(space(0, u64::MAX).unwrap().used_per_mille, 1000);
        assert_eq!(space(u64::MAX, 500).unwrap().used_per_mille, 0);
        assert_eq!(space(2, 3).unwrap().used_per_mille, 333);
    }

    #[test]
    #[ignore = "Reads only the fixed drives of this PC for a local release check"]
    fn fixed_volume_labels_agree_with_windows() {
        let labels: serde_json::Value = serde_json::from_str(
            &std::env::var("FILESKIFF_TEST_VOLUME_LABELS")
                .expect("supply a local JSON map of fixed drive roots to labels"),
        )
        .unwrap();
        let mut read = 0;
        let mut labelled = 0;
        for entry in files::locations().into_iter().filter(|place| place.fixed) {
            let Ok(space) = files::drive_space(&entry.path) else {
                continue;
            };
            assert!(space.available <= space.total);
            let name = files::drive_label(&entry);
            let letter = entry.path.trim_end_matches('\\');
            assert!(name.ends_with(&format!("({letter})")));
            let label = labels[&entry.path]
                .as_str()
                .expect("independent drive read")
                .trim();
            if !label.is_empty() {
                assert!(name == format!("{label} ({letter})"));
                labelled += 1;
            } else {
                assert!(name == entry.name);
            }
            read += 1;
        }
        assert!(read > 0);
        println!("fixed drive checks {read}, named {labelled}");
    }
}
