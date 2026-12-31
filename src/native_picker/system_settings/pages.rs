use super::*;

use super::super::settings::{card, note};

pub(super) fn separator(p: Palette) -> Div {
    div().w_full().flex_none().h(px(1.)).bg(p.divider)
}
const ICON_SLOT: f32 = 16.;
const ROW_GAP: f32 = 12.;

fn needs_retry(bg: &Value) -> bool {
    [("dialogs", "dialogsActive"), ("winE", "winEActive")]
        .iter()
        .any(|&(saved, active)| bg[saved] == true && bg[active] != true)
}

pub(super) fn row(
    title: &'static str,
    hint: &str,
    symbol: &'static str,
    control: impl IntoElement,
    p: Palette,
) -> Div {
    let copy = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .text_size(px(13.))
        .child(title)
        .when(!hint.is_empty(), |d| d.child(note(hint.to_owned(), p)));
    div()
        .flex()
        .items_center()
        .gap(px(ROW_GAP))
        .min_h(px(54.))
        .py(px(11.))
        .w_full()
        .flex_shrink_0()
        .when(!symbol.is_empty(), |d| {
            d.child(
                glyph(symbol)
                    .w(px(ICON_SLOT))
                    .text_color(p.dim)
                    .flex_shrink_0(),
            )
        })
        .child(copy)
        .child(control)
}

impl SystemSettings {
    pub(super) fn switch(
        &self,
        id: &'static str,
        title: &'static str,
        on: bool,
        change: Option<Change>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let enabled = change.is_some() && self.can_edit();
        self.focus_rows
            .track(id, div().flex_none().py_2(), cx)
            .child(
                Switch::new(id)
                    .checked(on)
                    .disabled(!enabled)
                    .color(p.active)
                    .accessibility_label(title)
                    .on_change(cx.listener(move |s, value: &bool, _, cx| {
                        if enabled && *value != on {
                            s.run(change.clone(), cx);
                        }
                    })),
            )
    }
    fn standby_switch(
        &self,
        key: &'static str,
        title: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let data = &self.state.background;
        let active = match key {
            "desktop" => data["desktopActive"] == true,
            "dialogs" => data["dialogsActive"] == true,
            _ => false,
        };
        let checked = active || data[key] == true;
        let enabled = data[key].is_boolean()
            && !(key == "startup" && data["startupError"].is_string())
            && !(key == "desktop" && self.state.busy());
        let payload = if matches!(key, "dialogAuto" | "dialogKeys" | "dialogs") {
            dialog_change(data, key, !checked)
        } else {
            json!({"action":key,"value":!checked})
        };
        self.switch(
            key,
            title,
            checked,
            enabled.then(|| Change::Background(payload)),
            p,
            cx,
        )
        .into_any_element()
    }
    fn retry(
        &self,
        id: &'static str,
        text: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let enabled = self.can_edit() && self.state.background.is_object();
        action(id, text, p, false)
            .when(!enabled, |d| d.opacity(0.4).cursor_default())
            .when(enabled, |d| {
                d.on_click(cx.listener(|s, _, _, cx| {
                    s.run(Some(Change::Background(json!({"action":"retry"}))), cx)
                }))
            })
            .into_any_element()
    }
    fn general(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let login = t("登录 Windows 时启动", "Start when I sign in to Windows");
        let bg = &self.state.background;
        let hint = bg["startupError"].as_str().unwrap_or_else(|| {
            t(
                "登录后静默启动，自动恢复已启用的文件夹监控。",
                "Start in the background and resume enabled folder monitors.",
            )
        });
        let button = if !self.services.scoped() && bg["tray"] == false {
            self.retry("resume", t("恢复后台", "Resume standby"), p, cx)
        } else {
            div()
                .text_size(px(12.))
                .text_color(p.active)
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_none()
                .when(bg["tray"] == true, |b| {
                    b.child(div().size(px(6.)).rounded_full().bg(p.active))
                        .child(t("运行中", "Running"))
                })
                .into_any_element()
        };
        card(p).child(row(login,hint,"",self.standby_switch("startup",login,p,cx),p))
            .child(separator(p))
            .child(row(t("关闭所有窗口后仍在系统托盘运行","FileSkiff stays in the system tray when all windows close"),
                t("单击托盘图标可重新打开。右键选择「退出青屿」可停止监控并完全退出。","Click the tray icon to reopen FileSkiff. Right-click it and choose Exit FileSkiff to stop monitoring and quit."),
                "",button,p))
    }
    fn desktop(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let bg = &self.state.background;
        let layout = &self.state.desktop;
        let on = bg["desktop"] == true;
        let paused = on && bg["desktopState"] == "paused";
        let name = t("启用青屿桌面", "Enable FileSkiff desktop");
        let hint = if paused {
            t(
                "桌面尚未就绪，请重试或关闭青屿桌面。",
                "Desktop is not ready. Retry or turn off FileSkiff desktop.",
            )
        } else if self.state.busy() {
            t("正在应用更改…", "Applying changes…")
        } else if on {
            t(
                "关闭后恢复 Windows 桌面，保留已设置的布局。",
                "Turn it off to restore the Windows desktop. Your layout is saved.",
            )
        } else {
            t(
                "保留壁纸，在桌面上整理文件夹、拖放和预览文件。",
                "Keep your wallpaper and put folders on your desktop to drag, drop and preview files.",
            )
        };
        let controls = div()
            .flex()
            .gap_2()
            .items_center()
            .when(paused, |d| {
                d.child(self.retry("retry-desktop", t("重试", "Retry"), p, cx))
            })
            .child(self.standby_switch("desktop", name, p, cx));
        let can_edit = self.can_edit() && layout["revision"].is_u64() && !self.state.busy();
        let main = card(p)
            .child(row(name, hint, "\u{e91b}", controls, p))
            .child(separator(p))
            .child(self.widget_shortcut(on && can_edit, p, cx));
        let patch = |key: &str, value: Value| {
            Change::Layout(json!({"action":"set","revision":layout["revision"],(key):value}))
        };
        let visible = t("显示桌面图标和组件", "Show desktop icons and widgets");
        let double = t(
            "双击空白处显示或隐藏",
            "Double-click empty space to show or hide",
        );
        let hide = layout["hidden"] == true;
        let dbl = layout["hideOnDoubleClick"] == true;
        let interactive = layout["wallpaperInput"] != false;
        let wallpaper = t("壁纸交互", "Wallpaper interaction");
        let mut sizes = div().flex().flex_wrap().gap_1().items_center().py_2();
        for (size, label) in [
            ("small", t("小图标", "Small icons")),
            ("medium", t("中图标", "Medium icons")),
            ("large", t("大图标", "Large icons")),
        ] {
            let current = layout["desktopSize"] == size;
            let change = patch("desktopSize", json!(size));
            let button = div()
                .id(size)
                .flex()
                .items_center()
                .justify_center()
                .px_3()
                .py(px(6.))
                .text_size(px(12.))
                .rounded_md()
                .when(current, |b| b.bg(p.soft).text_color(p.active))
                .when(!can_edit, |b| b.opacity(0.6))
                .when(!current && can_edit, |b| {
                    b.cursor_pointer()
                        .hover(move |d| d.bg(p.over))
                        .on_click(cx.listener(move |s, _, _, cx| s.run(Some(change.clone()), cx)))
                })
                .child(label);
            sizes = sizes.child(button);
        }
        let options = card(p)
            .when(!on, |d| {
                d.child(
                    note(
                        t(
                            "以下设置在启用青屿桌面后生效。",
                            "The settings below take effect when you enable FileSkiff desktop.",
                        ),
                        p,
                    )
                    .pt_3(),
                )
            })
            .child(row(
                visible,
                t(
                    "隐藏后可右键桌面，选择「显示桌面图标」恢复。",
                    "To bring them back, right-click the desktop and choose Show desktop icons.",
                ),
                "",
                self.switch(
                    "desktop-visible",
                    visible,
                    !hide && layout.is_object(),
                    can_edit.then(|| patch("hidden", json!(!hide))),
                    p,
                    cx,
                ),
                p,
            ))
            .child(separator(p))
            .child(row(
                wallpaper,
                t("使用 Wallpaper Engine 时，可直接点击桌面空白处与壁纸互动。青屿保留右键、双击和框选。","Click empty desktop space to interact with Wallpaper Engine. Right-click, double-click and drag selection still work."),
                "",
                self.switch("desktop-wallpaper",wallpaper,interactive && layout.is_object(),
                    can_edit.then(||patch("wallpaperInput",json!(!interactive))),p,cx),
                p,
            ))
            .child(separator(p))
            .child(row(
                double,
                "",
                "",
                self.switch(
                    "desktop-double",
                    double,
                    dbl,
                    can_edit.then(|| patch("hideOnDoubleClick", json!(!dbl))),
                    p,
                    cx,
                ),
                p,
            ))
            .child(separator(p))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .py_1()
                    .child(
                        div()
                            .text_size(px(13.))
                            .child(t("桌面图标大小", "Desktop icon size")),
                    )
                    .child(sizes),
            );
        let tip=div().flex().items_start().gap_2().child(glyph("\u{e8b7}").text_color(p.active))
            .child(note(t("右键桌面空白处，选择「添加组件」来映射文件夹或查看天气。在组件的「…」菜单中设置自动折叠。在全盘搜索中点「固定到桌面」可保存搜索条件。",
                "Right-click the desktop and choose Add widget to map a folder or check the weather. Use the widget’s More menu for auto-collapse. In Search, use Pin to desktop to save filters."),p).min_w_0().flex_1());
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(main)
            .child(options)
            .child(card(p).child(row(t("原生映射窗口","Native folder board"),
                t("用 GPUI 在独立窗口浏览已有映射，桌面布局保持不变。","Browse mapped folders in a separate GPUI window without changing the desktop layout."),
                "\u{e8b7}",action("gpui-board",t("打开","Open"),p,false)
                    .on_click(cx.listener(|s,_,_,cx|{
                        if let Err(e)=super::super::mapping_trial(&s.services.roots,None){s.message=e;cx.notify();}
                    })),p)))
            .child(tip)
    }
    fn shell_card(&self, path: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let data = &self.state.shell;
        let state = shell_state(data, path);
        let title = if path {
            t("将 fileskiff 加入用户 PATH", "Add fileskiff to your PATH")
        } else {
            t("Windows 右键菜单", "Windows context menu")
        };
        let enabled = state["enabled"] == true;
        let allowed = self.can_edit() && writable(data, path);
        let repair = state["stale"] == true || state["partial"] == true;
        let elsewhere = path && repair && !enabled && state["available"] == true;
        let conflict = state["conflict"] == true;
        let change = |enable| Change::Shell {
            path,
            enable,
            previous: state.clone(),
        };
        let hint = if path {
            t(
                "重新打开终端后，即可在任意目录运行 fileskiff。",
                "Reopen your terminal to run fileskiff from any folder.",
            )
        } else {
            t(
                "常用操作集中在「青屿」子菜单。Windows 11 中可能需要先点「显示更多选项」。",
                "Find your commands under FileSkiff. On Windows 11, you may need to choose Show more options first.",
            )
        };
        let controls = if writable(data, path) && repair {
            let title = if elsewhere {
                t("绑定当前版本", "Use this version")
            } else if path {
                t("修复命令", "Repair command")
            } else {
                t("修复菜单", "Repair menu")
            };
            let set = change(true);
            let unset = change(false);
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    action(if path { "fix-path" } else { "fix-menu" }, title, p, false)
                        .when(!allowed, |d| d.opacity(0.45).cursor_default())
                        .when(allowed, |d| {
                            d.tab_index(0).on_click(
                                cx.listener(move |s, _, _, cx| s.run(Some(set.clone()), cx)),
                            )
                        }),
                )
                .child(
                    action(
                        if path { "remove-path" } else { "remove-menu" },
                        t("移除", "Remove"),
                        p,
                        false,
                    )
                    .when(!allowed, |d| d.opacity(0.45).cursor_default())
                    .when(allowed, |d| {
                        d.tab_index(0).on_click(
                            cx.listener(move |s, _, _, cx| s.run(Some(unset.clone()), cx)),
                        )
                    }),
                )
                .into_any_element()
        } else {
            self.switch(
                if path { "user-path" } else { "shell-menu" },
                title,
                enabled,
                allowed.then(|| change(!enabled)),
                p,
                cx,
            )
            .into_any_element()
        };
        let mut group = card(p).child(row(
            title,
            hint,
            if path { "\u{e756}" } else { "\u{e8a5}" },
            controls,
            p,
        ));
        let failure = state["error"]
            .as_str()
            .or_else(|| state["menuError"].as_str());
        let info = if let Some(e) = failure {
            e
        } else if conflict && path {
            t(
                "命令目录中有其他文件，青屿无法修改或移除它。",
                "The command folder contains other files. FileSkiff cannot change or remove it.",
            )
        } else if conflict {
            t(
                "同名菜单项含有其他程序的内容，青屿无法修改或移除它。",
                "This menu entry contains data from another app. FileSkiff cannot change or remove it.",
            )
        } else if elsewhere {
            t(
                "命令已指向另一份青屿。需要切换时再绑定当前版本。",
                "The command points to another installation. Switch only if you want to use this one.",
            )
        } else if repair && path {
            t(
                "命令缺失或已过期，请修复以使用当前程序。",
                "The command is missing or outdated. Repair it to use the current EXE.",
            )
        } else if repair {
            t(
                "菜单与当前程序不一致。更新菜单可同步程序路径和显示名称。",
                "Update the menu to match the current EXE path and display name.",
            )
        } else if path && state["shadowed"] == true {
            t(
                "PATH 中的其他同名程序可能优先运行。请检查 PATH 顺序，或使用完整的 EXE 路径。",
                "Another fileskiff command on your PATH may run first. Check your PATH order or use the full EXE path.",
            )
        } else if path && state["external"] == true {
            t(
                "此目录已在 PATH 中。关闭时只移除青屿创建的命令，保留原有 PATH 项。",
                "This folder is already on your PATH. Turning this off removes only the FileSkiff command and keeps your existing PATH entry.",
            )
        } else {
            ""
        };
        if !info.is_empty() {
            group = group.child(
                note(info.to_owned(), p)
                    .pb_3()
                    .pl(px(ICON_SLOT + ROW_GAP))
                    .when(conflict || failure.is_some(), |d| d.text_color(p.danger)),
            );
        }
        if !path && data["menuItems"].is_array() {
            group = group
                .child(separator(p))
                .child(self.options_editor(Choices::Menu, p, cx));
        }
        group
    }

    fn dialogs(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let state = &self.state.background;
        let name = t("用青屿选择文件", "Choose with FileSkiff");
        let hint = t(
            "接收普通应用的「打开」「另存为」和「选择文件夹」请求。覆盖确认和权限提示仍由原应用处理。",
            "Use FileSkiff for supported Open, Save As and folder dialogs in non-elevated apps. The original app handles overwrite and permission prompts.",
        );
        let mut group = card(p).child(row(
            name,
            hint,
            "\u{e8b7}",
            self.standby_switch("dialogs", name, p, cx),
            p,
        ));
        if state["dialogs"] != true && state["dialogsActive"] != true && !self.services.scoped() {
            return group;
        }
        let auto = t("自动用青屿选择", "Open the FileSkiff picker automatically");
        let keys = t("在文件窗口中使用快捷键", "Use shortcuts in file dialogs");
        let auto_hint = if state["dialogAuto"] == true {
            t(
                "点「取消」结束本次选择。按 F12 或点「在系统窗口继续」可切回 Windows。",
                "Cancel ends the selection. Press F12 or choose “Continue in Windows” to switch back to Windows.",
            )
        } else {
            t(
                "先显示 Windows 窗口。按 Ctrl+Shift+O 唤起青屿，按 F12 切回。",
                "Windows opens first. Press Ctrl+Shift+O to use FileSkiff and F12 to switch back.",
            )
        };
        let back =
            crate::native_picker::keys::label(cx, crate::native_picker::keys::Scope::Picker, "F12");
        let auto_hint = if back.is_empty() {
            let switch = t(
                "点「在系统窗口继续」可切回 Windows。",
                "Choose “Continue in Windows” to switch back to Windows.",
            );
            if state["dialogAuto"] == true {
                switch.to_string()
            } else {
                format!("Ctrl+Shift+O   {name}   ·   {switch}")
            }
        } else {
            auto_hint.replace("F12", &back)
        };
        let key_hint = if state["dialogKeys"] == true {
            format!(
                "Ctrl+Shift+O   {}\nCtrl+G   {}",
                name,
                t("切换到青屿当前目录", "Go to the active FileSkiff folder")
            )
        } else {
            String::new()
        };
        group = group
            .child(separator(p))
            .child(
                row(
                    auto,
                    &auto_hint,
                    "",
                    self.standby_switch("dialogAuto", auto, p, cx),
                    p,
                )
                .pl(px(ICON_SLOT + ROW_GAP)),
            )
            .child(separator(p))
            .child(
                row(
                    keys,
                    &key_hint,
                    "",
                    self.standby_switch("dialogKeys", keys, p, cx),
                    p,
                )
                .pl(px(ICON_SLOT + ROW_GAP)),
            );
        let names = state["dialogExcluded"]
            .as_array()
            .map_or(&[][..], |v| v.as_slice());
        let enabled = self.can_edit() && state["dialogs"] == true;
        let disclosure = div()
            .id("exclusions")
            .role(Role::Button)
            .aria_label(t("排除的应用", "Excluded apps"))
            .aria_expanded(self.show_exclusions)
            .tab_index(0)
            .rounded_md()
            .focus_visible(move |d| d.bg(p.soft))
            .hover(move |d| d.bg(p.over))
            .flex()
            .gap(px(ROW_GAP))
            .items_center()
            .py_3()
            .text_size(px(13.))
            .cursor_pointer()
            .text_color(p.active)
            .child(
                glyph(if self.show_exclusions {
                    "\u{e70d}"
                } else {
                    "\u{e76c}"
                })
                .w(px(ICON_SLOT))
                .text_size(px(11.)),
            )
            .child(t("排除的应用", "Excluded apps"))
            .when(!names.is_empty(), |d| d.child(names.len().to_string()))
            .on_click(cx.listener(|s, _, _, cx| {
                s.show_exclusions = !s.show_exclusions;
                cx.notify();
            }));
        group = group.child(separator(p)).child(disclosure);
        if self.show_exclusions {
            let add = action("exclude-add", t("添加", "Add"), p, false)
                .when(!enabled, |d| d.opacity(0.45).cursor_default())
                .when(enabled, |d| {
                    d.on_click(cx.listener(|s, _, _, cx| s.add_exclusion(cx)))
                });
            let mut sub = div()
                .pl(px(ICON_SLOT + ROW_GAP))
                .flex()
                .flex_col()
                .pb_3()
                .gap_2()
                .child(note(
                    t(
                        "这些应用只使用原生窗口，青屿不会自动唤起或接管快捷键。",
                        "Excluded apps use their own dialogs without FileSkiff tools or shortcuts.",
                    ),
                    p,
                ))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div().flex_1().min_w_0().child(
                                super::super::view::field(Input::new(&self.excluded), p)
                                    .disabled(!enabled),
                            ),
                        )
                        .child(add),
                );
            for (i, name) in names.iter().filter_map(Value::as_str).enumerate() {
                let name = name.to_owned();
                let remove = icon_button("exclude-remove", "\u{e711}", p)
                    .tooltip(crate::native_picker::view::hint(t("移除", "Remove"), ""))
                    .when(enabled, |d| {
                        d.on_click(cx.listener({
                            let app = name.clone();
                            move |s, _, _, cx| s.change_exclusions(None, Some(&app), cx)
                        }))
                    });
                sub = sub.child(
                    div()
                        .id(("exclude-entry", i))
                        .flex()
                        .items_center()
                        .rounded_md()
                        .bg(p.field)
                        .pl_2()
                        .child(div().flex_1().truncate().text_size(px(13.)).child(name))
                        .child(remove),
                );
            }
            group = group.child(sub);
        }
        group
    }
    fn examples(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        use gpui_component::tooltip::Tooltip;
        let info = &self.state.shell;
        let mut heading = div().flex().items_center().gap_2().child(
            div()
                .flex_1()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t("命令示例", "Command examples")),
        );
        if let Some(path) = info["programPath"].as_str() {
            let path = path.to_owned();
            heading = heading.child(
                action(
                    "copy-shell-path",
                    if self.copied == Some("exe") {
                        t("已复制", "Copied")
                    } else {
                        t("复制程序路径", "Copy program path")
                    },
                    p,
                    false,
                )
                .on_click(cx.listener(move |s, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                    s.copied = Some("exe");
                    cx.notify();
                })),
            );
        }
        let hint = if info["shortCommands"] == true {
            t(
                "点击命令查看用法，点击右侧图标复制。",
                "Click a command for details or use its copy icon.",
            )
        } else {
            t(
                "点击命令可查看用法。在终端运行短命令前，请先绑定上方 PATH。",
                "Click a command for details. Link PATH above to run short commands in a terminal.",
            )
        };
        let mut body = card(p).py_3().gap_2().child(heading).child(note(hint, p));
        for (i, (key, label, field, sample)) in [
            (
                "open",
                t("打开当前目录", "Open current folder"),
                "openCommand",
                "fileskiff --open .",
            ),
            (
                "select",
                t("定位文件", "Locate file"),
                "selectCommand",
                r#"fileskiff --select "C:\Windows\notepad.exe""#,
            ),
            (
                "preview",
                t("快速预览", "Quick Look"),
                "previewCommand",
                r#"fileskiff --preview "C:\Windows\win.ini""#,
            ),
            (
                "query",
                t("查询活动窗口", "Query active window"),
                "queryCommand",
                "fileskiff --query active --json",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let command = info[field].as_str().unwrap_or(sample).to_owned();
            let copied = self.copied == Some(key);
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.))
                    .child(div().w(px(113.)).text_color(p.dim).child(label))
                    .child(
                        div()
                            .id(("example-help", i))
                            .flex_1()
                            .min_w_0()
                            .cursor_pointer()
                            .font_family("Consolas")
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .bg(p.field)
                            .hover(move |d| d.bg(p.over))
                            .child(command.clone())
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(HelpTopic(key)))),
                    )
                    .child(
                        div()
                            .id(("example-copy", i))
                            .rounded_md()
                            .p_1()
                            .cursor_pointer()
                            .hover(move |d| d.bg(p.over))
                            .text_color(if copied { p.active } else { p.dim })
                            .child(glyph(if copied { "\u{e73e}" } else { "\u{e8c8}" }))
                            .tooltip(move |w, cx| {
                                Tooltip::new(if copied {
                                    t("已复制", "Copied")
                                } else {
                                    t("复制", "Copy")
                                })
                                .build(w, cx)
                            })
                            .on_click(cx.listener(move |s, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                                s.copied = Some(key);
                                cx.notify();
                            })),
                    ),
            );
        }
        body
    }
    fn direct_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let info = &self.state.shell;
        let state = &info["direct"];
        let title = t("用青屿直接打开文件夹", "Open folders directly in FileSkiff");
        let edit = |enable| Change::Direct {
            enable,
            previous: direct_snapshot(info),
        };
        let bridge = &info["adminFolders"];
        let writable = direct_writable(info);
        let enabled = state["enabled"] == true;
        let hint = if enabled && bridge["enabled"] != true {
            t(
                "当前仅能接收普通应用的请求。关闭后重新开启，并确认管理员授权。",
                "Only requests from regular apps are active. Turn this off and back on, then approve the administrator prompt.",
            )
        } else {
            t(
                "支持普通应用和管理员应用打开文件夹或定位文件。启用和移除组件时需管理员授权，青屿仍以普通权限运行。",
                "Open folders or reveal files from regular and elevated apps. Setup and removal require administrator approval. FileSkiff runs without elevation.",
            )
        };
        let controls = self.switch(
            "direct-open",
            title,
            enabled,
            writable.then(|| edit(!enabled)),
            p,
            cx,
        );
        let mut group = card(p).child(row(title, hint, "\u{e8da}", controls, p));
        let error = info["directError"]
            .as_str()
            .or_else(|| info["adminFoldersError"].as_str())
            .or_else(|| {
                (state["conflict"] == true).then(|| {
                    t(
                        "已有其他程序设置了文件夹的打开方式，未作更改。",
                        "Another app manages folder opening. No changes were made.",
                    )
                })
            })
            .or_else(|| {
                (bridge["conflict"] == true).then(|| {
                    t(
                        "无法验证青屿文件夹组件或其归属。",
                        "Could not verify the FileSkiff folder bridge or its owner.",
                    )
                })
            });
        if let Some(text) = error {
            group = group.child(
                note(text.to_owned(), p)
                    .pl(px(28.))
                    .pb_3()
                    .text_color(p.danger),
            );
        }
        group
    }

    fn explorer_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let bg = &self.state.background;
        let ready = bg["winE"].is_boolean();
        let shortcut = bg["winE"] == true || bg["winEActive"] == true;
        let title = t("使用 Win+E 打开青屿", "Use Win+E to open FileSkiff");
        let win_e = row(
            title,
            t(
                "开启后，按 Win+E 即可打开青屿或唤回最近使用的窗口。",
                "Use Win+E to open FileSkiff or bring back your most recent window.",
            ),
            "\u{e765}",
            self.switch(
                "winE",
                title,
                shortcut,
                ready.then(|| {
                    Change::Background(
                        json!({"action":"winE","value":!shortcut,"previous":{"winE":bg["winE"]}}),
                    )
                }),
                p,
                cx,
            ),
            p,
        );
        let group = card(p).child(win_e);
        div()
            .flex()
            .flex_col()
            .gap(px(7.))
            .flex_none()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        note(t("后台联动", "Tray integrations"), p).font_weight(FontWeight::MEDIUM),
                    )
                    .child(
                        note(
                            t(
                                "仅在青屿驻留托盘时生效，退出后恢复。",
                                "These options apply only while FileSkiff runs in the tray.",
                            ),
                            p,
                        )
                        .min_w_0(),
                    ),
            )
            .child(group)
    }
    fn integration(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(self.direct_card(p, cx))
            .child(self.explorer_card(p, cx))
            .child(self.dialogs(p, cx))
            .child(self.shell_card(false, p, cx))
            .child(self.association_card(p, cx))
            .child(self.shell_card(true, p, cx))
            .child(self.examples(p, cx))
    }
}
impl Render for SystemSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let base = div()
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(p.ink);
        let controls = match self.page {
            Section::General => self.general(p, cx),
            Section::Indexing => self.indexing(p, cx),
            Section::Desktop => self.desktop(p, cx),
            Section::Integration => self.integration(p, cx),
            Section::Hidden => return base,
        };
        let mut messages = self.state.issues.clone();
        if !self.message.is_empty() {
            messages.push(self.message.clone());
        }
        let bg = &self.state.background;
        let retry = self.page == Section::Integration && needs_retry(bg);
        if retry && let Some(message) = bg["warning"].as_str() {
            messages.push(message.to_owned());
        }
        let mut panel = base;
        let normal = self.page == Section::General;
        let scoped = self.services.scoped();
        if scoped {
            panel = panel.child(note(protected(), p).text_color(p.dim));
        }
        let problem = !messages.is_empty();
        if problem || (!normal && (self.loading || (self.writing && !self.editors.saving) || retry))
        {
            let text = if problem {
                messages.join("\n")
            } else if self.writing {
                t("正在应用更改…", "Applying changes…").into()
            } else if self.loading {
                t("正在读取状态…", "Reading status…").into()
            } else {
                String::new()
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        note(text, p)
                            .flex_1()
                            .min_w_0()
                            .when(problem, |d| d.text_color(p.danger)),
                    )
                    .when(retry && !scoped, |d| {
                        d.child(self.retry("resume-services", t("重试", "Retry"), p, cx))
                    })
                    .when(normal, |d| {
                        d.child(
                            action("system-refresh", t("刷新状态", "Refresh status"), p, false)
                                .when(self.can_refresh(), |d| {
                                    d.on_click(cx.listener(|s, _, _, cx| s.refresh(cx)))
                                })
                                .when(!self.can_refresh(), |d| d.opacity(0.5).cursor_default()),
                        )
                    }),
            );
        }
        panel.child(controls)
    }
}

#[cfg(test)]
mod explorer_tests {
    use super::{json, needs_retry};

    #[test]
    fn obsolete_window_handoffs_do_not_request_background_retry() {
        assert!(!needs_retry(
            &json!({"explorerLaunch":true,"folderOpen":true})
        ));
        assert!(needs_retry(&json!({"winE":true,"winEActive":false})));
        assert!(!needs_retry(&json!({"winE":true,"winEActive":true})));
        assert!(needs_retry(&json!({"dialogs":true,"dialogsActive":false})));
    }
}
