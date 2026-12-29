use super::{actions::CommandId as Cmd, *};

fn tool(
    id: &'static str,
    symbol: &'static str,
    label: &'static str,
    key: &'static str,
    p: Palette,
) -> Stateful<Div> {
    icon_button(id, symbol, p)
        .role(Role::Button)
        .aria_label(label)
        .tooltip(crate::native_picker::view::hint(label, key))
}
fn theme_line(p: Palette) -> Div {
    div().w(px(1.)).h(px(21.)).mx_1().flex_none().bg(p.edge)
}
impl Board {
    fn title_bar(&self, p: Palette, cx: &Context<Self>) -> Div {
        let title = self
            .sets
            .get(self.current)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        let multiple = self.sets.len() > 1;
        let board = div()
            .id("board-set")
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .px_2()
            .h(px(34.))
            .rounded_md()
            .child(glyph("\u{e8a9}").text_color(p.active).text_size(px(17.)))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(multiple, |d| {
                d.cursor_pointer()
                    .hover(move |d| d.bg(p.over))
                    .tooltip(crate::native_picker::view::hint(
                        t("切换桌面组件", "Switch desktop widgets"),
                        "Ctrl+PageUp / Ctrl+PageDown",
                    ))
                    .child(glyph("\u{e70d}").text_size(px(11.)))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.menu = Some((Menu::Sets, point(px(12.), px(46.))));
                        cx.notify();
                    }))
            });
        let (caption, attention) = self.tasks.read(cx).badge();
        let busy = self.tasks.read(cx).busy();
        let search = view::field(Input::new(&self.query), p)
            .prefix(glyph("\u{e721}").text_color(p.dim))
            .cleanable(true);
        div()
            .h(px(58.))
            .flex_none()
            .flex()
            .items_center()
            .px_3()
            .gap_2()
            .bg(p.panel)
            .child(div().flex_1().min_w_0().flex().child(board))
            .child(
                div()
                    .w(relative(0.32))
                    .min_w(px(152.))
                    .max_w(px(340.))
                    .child(search),
            )
            .child(
                tool(
                    "plus",
                    "\u{e710}",
                    t("添加临时文件夹", "Add temporary folder"),
                    "Ctrl+T",
                    p,
                )
                .text_color(p.active)
                .when(self.adding, |d| d.opacity(0.45))
                .on_click(cx.listener(|s, _, w, cx| s.action(Cmd::AddFolder, w, cx))),
            )
            .child(
                tool("refresh", "\u{e72c}", t("刷新", "Refresh"), "F5", p)
                    .on_click(cx.listener(|s, _, w, cx| s.action(Cmd::Reload, w, cx))),
            )
            .child(theme_line(p))
            .child(
                div()
                    .id("jobs")
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .rounded_md()
                    .px_2()
                    .gap_2()
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.over))
                    .when(busy || attention, |d| {
                        d.bg(p.soft)
                            .text_color(if attention { p.danger } else { p.active })
                    })
                    .tooltip(crate::native_picker::view::hint(
                        t("文件操作中心", "File operations"),
                        "F12",
                    ))
                    .child(glyph("\u{e896}"))
                    .when(busy, |d| d.child(div().text_size(px(12.)).child(caption)))
                    .on_click(cx.listener(|s, _, w, cx| s.open_tasks(false, w, cx))),
            )
            .child(
                tool("more", "\u{e712}", t("更多", "More"), "", p).on_click(cx.listener(
                    |s, _, w, cx| {
                        s.menu = Some((
                            Menu::Options,
                            point(w.viewport_size().width - px(236.), px(48.)),
                        ));
                        cx.notify();
                    },
                )),
            )
    }

    fn tab_bar(&self, p: Palette, cx: &Context<Self>) -> Div {
        let wide = self.groups.len() <= 4;
        let mut line = div()
            .id("folder-board-tabs")
            .flex()
            .w_full()
            .h_full()
            .gap_1()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);
        for (index, g) in self.groups.iter().enumerate() {
            let active = self.active == index;
            let title = g.title.clone();
            let path = g.path.clone();
            let tab = div()
                .id(("mapping-tab", index))
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .h(px(36.))
                .rounded_md()
                .min_w_0()
                .px_3()
                .cursor_pointer()
                .when(wide, |d| d.flex_1())
                .when(!wide, |d| d.flex_none().w(px(154.)))
                .text_color(if active { p.active } else { p.dim })
                .when(active, |d| d.bg(p.soft))
                .hover(move |d| {
                    d.bg(if active { p.soft } else { p.over })
                        .text_color(p.active)
                })
                .child(glyph(if active { "\u{e838}" } else { "\u{e8b7}" }).text_size(px(15.)))
                .child(
                    div()
                        .truncate()
                        .text_size(px(appearance::BODY))
                        .when(active, |d| d.font_weight(FontWeight::MEDIUM))
                        .child(title),
                )
                .child(
                    div()
                        .flex_none()
                        .px_1()
                        .text_size(px(12.))
                        .text_color(if active { p.active } else { p.dim })
                        .child(if !g.issue.is_empty() {
                            "!".to_string()
                        } else if g.seen {
                            g.items.len().to_string()
                        } else {
                            "…".into()
                        }),
                )
                .when(active && !g.saved, |d| {
                    d.child(
                        icon_button("close-temp", "\u{e711}", p)
                            .size(px(21.))
                            .tooltip(crate::native_picker::view::hint(
                                t("关闭临时标签", "Close temporary tab"),
                                "Ctrl+W",
                            ))
                            .on_click(cx.listener(|s, _, w, cx| {
                                cx.stop_propagation();
                                s.close_temporary(w, cx);
                            })),
                    )
                })
                .tooltip(move |w, cx| Tooltip::new(path.clone()).build(w, cx))
                .on_click(cx.listener(move |s, _, w, cx| s.switch(index, w, cx)));
            line = line.child(self.drop_tab(tab, index, cx));
        }
        div()
            .flex_none()
            .h(px(47.))
            .px_3()
            .pb_2()
            .bg(p.panel)
            .border_b_1()
            .border_color(p.edge)
            .child(line)
    }
    fn navigation(&self, p: Palette, cx: &Context<Self>) -> Div {
        let g = &self.groups[self.active];
        let root = Path::new(&g.root);
        let inside = !data::same(&g.path, &g.root);
        let tip = g.path.clone();
        let mut trail = div()
            .flex()
            .items_center()
            .min_w_0()
            .flex_1()
            .overflow_hidden()
            .gap_1()
            .text_size(px(13.))
            .child(
                tool(
                    "parent",
                    "\u{e74a}",
                    t("上一级", "Up"),
                    "Alt+↑ / Backspace",
                    p,
                )
                .when(!inside, |d| d.opacity(0.32))
                .on_click(cx.listener(|s, _, w, cx| s.up(w, cx))),
            );
        let mut parts = vec![(
            g.root.clone(),
            if inside {
                g.title.clone()
            } else {
                g.path.clone()
            },
        )];
        if let Ok(relative) = Path::new(&g.path).strip_prefix(root) {
            let mut path = root.to_owned();
            for element in relative.iter() {
                path.push(element);
                parts.push((
                    path.to_string_lossy().into_owned(),
                    element.to_string_lossy().into_owned(),
                ))
            }
        }
        let total = parts.len();
        for (idx, (path, part)) in parts.into_iter().enumerate() {
            if idx > 0 && idx + 2 < total {
                continue;
            }
            if idx != 0 {
                if idx > 1 && idx + 2 == total {
                    trail = trail.child("…");
                }
                trail = trail.child(glyph("\u{e76c}").text_size(px(10.)));
            }
            let last = idx + 1 == total;
            trail = trail.child(
                div()
                    .id(("crumb", idx))
                    .min_w_0()
                    .truncate()
                    .rounded_md()
                    .px_1()
                    .py_1()
                    .text_color(if last { p.ink } else { p.dim })
                    .when(last, |d| {
                        d.cursor_text()
                            .tooltip(crate::native_picker::view::hint(
                                t("编辑地址", "Edit address"),
                                "Ctrl+L / Alt+D / F4",
                            ))
                            .hover(move |d| d.bg(p.over))
                            .on_click(cx.listener(|s, _, w, cx| s.edit_location(w, cx)))
                    })
                    .when(!last, |d| {
                        d.cursor_pointer().hover(move |v| v.bg(p.over)).on_click(
                            cx.listener(move |s, _, w, cx| s.navigate(path.clone(), w, cx)),
                        )
                    })
                    .child(part),
            )
        }
        let mut bar = div()
            .flex()
            .items_center()
            .h(px(46.))
            .px_3()
            .gap_1()
            .flex_none()
            .text_color(p.dim)
            .child(if self.editing {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(view::field(Input::new(&self.address), p))
            } else {
                trail
            })
            .child(
                icon_button("copy-current", "\u{e8c8}", p)
                    .tooltip(crate::native_picker::view::hint(
                        format!("{}\n{tip}", t("复制当前目录路径", "Copy folder path")),
                        "",
                    ))
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Some(g) = s.groups.get(s.active) {
                            cx.write_to_clipboard(ClipboardItem::new_string(g.path.clone()));
                            s.say(t("路径已复制", "Path copied").into(), cx);
                        }
                    })),
            )
            .child(
                tool(
                    "open-here",
                    "\u{e8a7}",
                    t("在原生主窗口打开", "Open in native browser"),
                    "",
                    p,
                )
                .on_click(cx.listener(|s, _, w, cx| s.action(Cmd::OpenHere, w, cx))),
            )
            .child(theme_line(p));
        for (i, label, symbol) in [
            (0, t("大图标", "Large icons"), "\u{e91b}"),
            (1, t("小图标", "Small icons"), "\u{eca5}"),
            (2, t("详细信息", "Details"), "\u{e8fd}"),
        ] {
            let active = i == self.mode;
            bar = bar.child(
                icon_button(["large", "small", "list"][i as usize], symbol, p)
                    .tooltip(crate::native_picker::view::hint(
                        format!("{} · {}", label, t("切换视图", "Change view")),
                        "F7",
                    ))
                    .when(active, |d| d.text_color(p.active).bg(p.soft))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.mode = i;
                        s.focus.focus(w, cx);
                        cx.notify();
                    })),
            );
        }
        bar
    }
    fn tile(&self, item: &Item, pos: usize, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = self.selected.contains(&item.path);
        let full = SharedString::from(item.path.clone());
        let size = match self.mode {
            2 => 23.,
            1 => 36.,
            _ => 56.,
        };
        let mut d = div()
            .id(full)
            .flex()
            .items_center()
            .h_full()
            .flex_none()
            .px_2()
            .min_w_0()
            .w(relative(1. / self.columns as f32))
            .rounded_lg()
            .border_1()
            .border_color(if selected {
                p.active.opacity(0.55)
            } else {
                transparent_black()
            })
            .when(selected, |d| d.bg(p.soft))
            .hover(move |d| d.bg(if selected { p.soft } else { p.over }))
            .when(self.tips, |d| {
                d.tooltip(super::super::view::mapped_item_tip(item.row(), p))
            });
        let icon = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(px(size))
            .child(self.art.icon(item, size, cx));
        if self.mode == 2 {
            d = d
                .gap_3()
                .child(icon)
                .child(div().truncate().flex_1().min_w_0().child(item.name.clone()))
                .child(
                    div()
                        .flex_none()
                        .text_color(p.dim)
                        .text_size(px(12.))
                        .w(px(146.))
                        .child(super::super::data::modified(Some(item.modified))),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(85.))
                        .text_right()
                        .text_size(px(12.5))
                        .text_color(p.dim)
                        .child(if item.dir {
                            String::new()
                        } else {
                            bytes(item.size)
                        }),
                )
        } else {
            d = d.flex_col().justify_center().gap_2().child(icon).child(
                div()
                    .w_full()
                    .line_height(px(16.))
                    .max_h(px(32.))
                    .overflow_hidden()
                    .line_clamp(2)
                    .text_center()
                    .text_size(px(if self.mode == 1 {
                        appearance::META
                    } else {
                        appearance::BODY
                    }))
                    .child(item.title.clone()),
            )
        }
        let path = item.path.clone();
        let path2 = path.clone();
        let d = d
            .on_click(cx.listener(move |s, ev: &ClickEvent, w, cx| {
                cx.stop_propagation();
                if !s
                    .shown
                    .get(pos)
                    .and_then(|i| s.groups.get(s.active)?.items.get(*i))
                    .is_some_and(|r| r.path == path)
                {
                    return;
                }
                s.focus.focus(w, cx);
                let m = ev.modifiers();
                s.select_pos(pos, m.control, m.shift, cx);
                if ev.click_count() == 2 && !m.shift && !m.control {
                    s.action(Cmd::Open, w, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    s.focus.focus(w, cx);
                    if !s.selected.contains(&path2) {
                        s.select_path(&path2, false, false, cx);
                    }
                    if let Some(g) = s.groups.get_mut(s.active) {
                        g.state.cursor = Some(path2.clone());
                    }
                    s.menu = Some((Menu::Item, e.position));
                    cx.notify();
                }),
            );
        self.draggable(d, item, cx)
    }
    fn content(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let g = &self.groups[self.active];
        let mut surface = div()
            .id("mapped-content")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .relative()
            .mx_3()
            .mb_2()
            .flex()
            .on_click(cx.listener(|s, _, w, cx| {
                s.focus.focus(w, cx);
                s.clear_selection(cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|s, e: &MouseDownEvent, _, cx| {
                    s.clear_selection(cx);
                    s.menu = Some((Menu::Background, e.position));
                    cx.notify();
                }),
            );
        if self.shown.is_empty() {
            let label = if !g.issue.is_empty() {
                g.issue.clone()
            } else if !g.seen {
                t("正在读取…", "Loading…").into()
            } else if g.state.filter.trim().is_empty() {
                t("此文件夹为空", "This folder is empty").into()
            } else {
                t("没有符合条件的项目", "No matching items").into()
            };
            surface = surface.child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .text_color(p.dim)
                    .child(glyph("\u{e8b7}").text_size(px(38.)).text_color(p.active))
                    .child(div().max_w(relative(0.8)).text_center().child(label)),
            );
        } else {
            let columns = self.columns;
            let height = match self.mode {
                2 => 40.,
                1 => 83.,
                _ => 111.,
            };
            let list = uniform_list(
                "mapped-rows",
                self.shown.len().div_ceil(columns),
                cx.processor(move |s, rows: std::ops::Range<usize>, _, cx| {
                    let mut lines = vec![];
                    for row in rows {
                        let mut line = div().flex().w_full().h(px(height)).pr_2().py(px(2.));
                        for i in row * columns..((row + 1) * columns).min(s.shown.len()) {
                            let item = &s.groups[s.active].items[s.shown[i]];
                            line = line.child(s.tile(item, i, p, cx));
                        }
                        lines.push(line);
                    }
                    lines
                }),
            )
            .track_scroll(&g.state.scroll)
            .size_full();
            surface = surface
                .child(list)
                .child(Scrollbar::vertical(&g.state.scroll).viewport_from_layout());
        }
        self.drop_body(surface, cx)
    }
    fn footer(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut status = String::new();
        if let Some(g) = self.groups.get(self.active) {
            let total = self.shown.len();
            let selected = self.selected.len();
            status = if selected > 0 {
                crate::i18n::fmt!("已选择 {selected} 项","Selected {selected}";selected)
            } else {
                crate::i18n::fmt!("{total} 项","{total} items";total)
            };
            let visible = &g.items[..g.items.len().min(36)];
            let ready = self.art.resolved(visible);
            if ready < visible.len() && g.state.filter.is_empty() && g.items.len() <= 36 {
                status.push_str(&format!(
                    "    ·    {} {ready}/{}",
                    t("图标", "Icons"),
                    visible.len()
                ));
            }
        }
        let focused_item = self.groups.get(self.active).and_then(|g| {
            let pos = if self.selected.len() == 1 {
                self.cursor()
            } else if self.shown.len() == 1 {
                Some(0)
            } else {
                None
            }?;
            g.items.get(*self.shown.get(pos)?)
        });
        let hint = if self.adding {
            t("正在选择文件夹…", "Choosing folder…").to_string()
        } else if !self.error.is_empty() {
            self.error.clone()
        } else if !self.notice.is_empty() {
            self.notice.clone()
        } else if let Some(item) = focused_item {
            if item.dir {
                item.name.clone()
            } else {
                format!("{}    ·    {}", item.name, bytes(item.size))
            }
        } else if self.groups.get(self.active).is_some_and(|g| !g.saved) {
            t(
                "临时标签仅在本窗口中保留",
                "Temporary tabs stay in this window",
            )
            .into()
        } else {
            String::new()
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .h(px(35.))
            .px_4()
            .border_t_1()
            .border_color(p.edge)
            .bg(p.panel)
            .text_size(px(12.))
            .text_color(p.dim)
            .child(status)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!self.error.is_empty(), |d| d.text_color(p.danger))
                    .child(hint),
            )
            .child(t("空格预览", "Space preview"))
            .child(theme_line(p))
            .child(
                t("F7 切换视图", "F7 changes view")
                    .replace("F7", &keys::label(cx, keys::Scope::Main, "F7")),
            )
    }
    fn menu(
        &self,
        which: Menu,
        at: Point<Pixels>,
        p: Palette,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let width = px(230.);
        let mut menu = div()
            .id("mapped-menu")
            .absolute()
            .w(width)
            .rounded_lg()
            .shadow_lg()
            .bg(p.bg)
            .py_1()
            .border_1()
            .border_color(p.edge)
            .occlude()
            .overflow_y_scroll()
            .text_size(px(13.));
        let mut length = 0;
        if which == Menu::Sets {
            for (idx, set) in self.sets.iter().enumerate() {
                let text = format!("{} · {}", idx + 1, set.title);
                menu = menu.child(
                    div()
                        .id(("mapping", idx))
                        .h(px(34.))
                        .flex()
                        .items_center()
                        .px_3()
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.over))
                        .child(div().truncate().child(text))
                        .on_click(cx.listener(move |s, _, w, cx| s.switch_set(idx, w, cx))),
                );
                length += 1;
            }
        } else {
            let mut items = vec![];
            if which == Menu::Item {
                if self.selected.len() == 1 {
                    items.push((Cmd::Open, "\u{e8e5}", t("打开", "Open"), "Enter"));
                    if self
                        .cursor()
                        .and_then(|i| self.groups[self.active].items.get(self.shown[i]))
                        .is_some_and(|r| r.dir)
                    {
                        items.push((
                            Cmd::OpenInTab,
                            "\u{e8a7}",
                            t("在新标签页中打开", "Open in new tab"),
                            "",
                        ));
                    }
                }
                items.extend([
                    (Cmd::Preview, "\u{e890}", t("预览", "Preview"), "Space"),
                    (Cmd::Cut, "\u{e8c6}", t("剪切", "Cut"), "Ctrl+X"),
                    (Cmd::Copy, "\u{e8c8}", t("复制", "Copy"), "Ctrl+C"),
                    (
                        Cmd::CopyPath,
                        "\u{e71b}",
                        t("复制路径", "Copy path"),
                        "Ctrl+Shift+C",
                    ),
                    (Cmd::ToShelf, "\u{e7b8}", t("加入暂存", "Add to shelf"), ""),
                ]);
                if self.selected.len() == 1 {
                    items.extend([
                        (
                            Cmd::Locate,
                            "\u{e8da}",
                            t("打开所在位置", "Open file location"),
                            "Ctrl+Enter",
                        ),
                        (
                            Cmd::Properties,
                            "\u{e946}",
                            t("属性", "Properties"),
                            "Alt+Enter",
                        ),
                    ]);
                }
            } else {
                if !self.groups.is_empty() {
                    items.extend([
                        (
                            Cmd::OpenHere,
                            "\u{e8a7}",
                            t("在原生主窗口打开", "Open in native browser"),
                            "",
                        ),
                        (Cmd::Paste, "\u{e77f}", t("粘贴", "Paste"), "Ctrl+V"),
                        (Cmd::Layout, "\u{e8fd}", t("切换视图", "Change view"), "F7"),
                        (Cmd::Reload, "\u{e72c}", t("刷新", "Refresh"), "F5"),
                    ]);
                }
                items.extend([
                    (
                        Cmd::AddFolder,
                        "\u{e710}",
                        t("添加临时文件夹", "Add temporary folder"),
                        "Ctrl+T",
                    ),
                    (
                        Cmd::Tasks,
                        "\u{e896}",
                        t("文件操作中心", "File operations"),
                        "F12",
                    ),
                ]);
            }
            for (i, (cmd, icon, title, hint)) in items.into_iter().enumerate() {
                menu = menu.child(
                    div()
                        .id(("board-action", i))
                        .h(px(34.))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.over))
                        .child(glyph(icon).text_color(p.dim))
                        .child(div().min_w_0().flex_1().truncate().child(title))
                        .child(
                            div()
                                .text_color(p.dim)
                                .text_size(px(11.))
                                .child(keys::caption(cx, keys::Scope::Main, hint)),
                        )
                        .on_click(cx.listener(move |s, _, w, cx| s.action(cmd, w, cx))),
                );
                length += 1;
            }
        }
        let size = w.viewport_size();
        let h = px(34. * length as f32 + 10.).min(size.height - px(16.));
        let left = at.x.min(size.width - width - px(8.)).max(px(8.));
        let top = at.y.min(size.height - h - px(8.)).max(px(8.));
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("menu-dismiss")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|s, _, _, cx| {
                            s.menu = None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|s, _, _, cx| {
                            s.menu = None;
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    ),
            )
            .child(menu.left(left).top(top).max_h(h))
    }
    fn preview_panel(&self, preview: &Preview, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let pos = preview.pos;
        let name = self.groups[self.active].items[self.shown[preview.sequence[pos]]]
            .name
            .clone();
        div()
            .id("mapping-preview")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .bg(p.bg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(46.))
                    .flex_none()
                    .px_3()
                    .border_b_1()
                    .border_color(p.edge)
                    .child(
                        icon_button("previous", "\u{e76b}", p)
                            .tooltip(crate::native_picker::view::hint_in(
                                keys::Scope::Preview,
                                t("上一项", "Previous item"),
                                "← / ↑",
                            ))
                            .when(pos == 0, |d| d.opacity(0.35))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.preview_to(pos.saturating_sub(1), cx)
                            })),
                    )
                    .child(div().text_color(p.dim).child(format!(
                        "{} / {}",
                        pos + 1,
                        preview.sequence.len()
                    )))
                    .child(
                        icon_button("next", "\u{e76c}", p)
                            .tooltip(crate::native_picker::view::hint_in(
                                keys::Scope::Preview,
                                t("下一项", "Next item"),
                                "→ / ↓",
                            ))
                            .when(pos + 1 == preview.sequence.len(), |d| d.opacity(0.35))
                            .on_click(cx.listener(move |s, _, _, cx| s.preview_to(pos + 1, cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        icon_button("close", "\u{e711}", p)
                            .tooltip(crate::native_picker::view::hint(
                                t("关闭预览", "Close preview"),
                                "Esc / Space",
                            ))
                            .on_click(cx.listener(|s, _, w, cx| s.dismiss(w, cx))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(preview.view.clone()),
            )
    }
}

impl Render for Board {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let width = f32::from(w.viewport_size().width) - 33.;
        self.columns = match self.mode {
            2 => 1,
            1 => (width / 88.).floor() as usize,
            _ => (width / 114.).floor() as usize,
        }
        .max(1);
        let mut view = div()
            .id("folder-board")
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .capture_any_mouse_down(super::super::drag_out::reset_stale_press)
            .capture_key_down(cx.listener(Self::keyboard))
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.ink)
            .font(appearance::interface_font())
            .text_size(px(appearance::BODY))
            .line_height(px(appearance::LINE))
            .child(self.title_bar(p, cx));
        if self.groups.is_empty() {
            let empty = div()
                .flex_1()
                .flex()
                .flex_col()
                .justify_center()
                .items_center()
                .gap_3()
                .child(glyph("\u{e8b7}").text_size(px(45.)).text_color(p.active))
                .child(if self.starting {
                    t("正在读取…", "Loading…")
                } else {
                    t("选择文件夹开始浏览", "Choose a folder to get started")
                })
                .when(!self.starting, |d| {
                    d.child(
                        action(
                            "choose",
                            t("添加临时文件夹", "Add temporary folder"),
                            p,
                            true,
                        )
                        .tooltip(crate::native_picker::view::hint(
                            t("添加临时文件夹", "Add temporary folder"),
                            "Ctrl+T",
                        ))
                        .on_click(cx.listener(|s, _, w, cx| s.add(w, cx))),
                    )
                });
            view = view.child(empty);
        } else {
            view = view
                .child(self.tab_bar(p, cx))
                .child(self.navigation(p, cx))
                .child(self.content(p, cx));
        }
        view = view.child(self.footer(p, cx));
        if let Some((which, at)) = self.menu {
            view = view.child(self.menu(which, at, p, w, cx));
        }
        if let Some(preview) = &self.preview {
            view = view.child(self.preview_panel(preview, p, cx));
        }
        if self.tasks_open {
            view = view.child(self.tasks.clone());
        }
        view
    }
}
