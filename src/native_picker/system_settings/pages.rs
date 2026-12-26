use super::*;

use super::super::settings::{card, note};

pub(super) fn separator(p: Palette) -> Div {
    div().w_full().flex_none().h(px(1.)).bg(p.divider)
}
const ICON_SLOT: f32 = 16.;
const ROW_GAP: f32 = 12.;

// The shortcut was an independent preference before the Explorer integration.
// Only an explicit choice should extend an existing shortcut to the icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExplorerMode {
    Off,
    ShortcutOnly,
    ShortcutAndIcon,
}

impl ExplorerMode {
    fn read(bg: &Value) -> Self {
        if bg["explorerLaunch"] == true || bg["explorerLaunchActive"] == true {
            Self::ShortcutAndIcon
        } else if bg["winE"] == true || bg["winEActive"] == true {
            Self::ShortcutOnly
        } else {
            Self::Off
        }
    }

    fn toggled(self) -> Self {
        if self == Self::Off {
            Self::ShortcutOnly
        } else {
            Self::Off
        }
    }

    fn toggle_icon(self) -> Self {
        match self {
            Self::ShortcutOnly => Self::ShortcutAndIcon,
            Self::ShortcutAndIcon => Self::ShortcutOnly,
            Self::Off => Self::Off,
        }
    }

    fn edit(self, bg: &Value) -> Value {
        json!({
            "action": if self == Self::ShortcutOnly { "winE" } else { "explorerLaunch" },
            "value": self != Self::Off,
            "previous": {"winE":bg["winE"], "explorerLaunch":bg["explorerLaunch"]}
        })
    }
}

fn needs_retry(bg: &Value) -> bool {
    [
        ("dialogs", "dialogsActive"),
        ("winE", "winEActive"),
        ("folderOpen", "folderOpenActive"),
        ("explorerLaunch", "explorerLaunchActive"),
    ]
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
        allowed: bool,
        change: Change,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let enabled = allowed && self.can_edit();
        Switch::new(id)
            .checked(on)
            .disabled(!enabled)
            .color(p.active)
            .accessibility_label(title)
            .on_change(cx.listener(move |s, value: &bool, _, cx| {
                if enabled && *value != on {
                    s.run(Some(change.clone()), cx);
                }
            }))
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
            "folderOpen" => data["folderOpenActive"] == true,
            "dialogs" => data["dialogsActive"] == true,
            _ => false,
        };
        let checked = active || data[key] == true;
        let enabled = data[key].is_boolean()
            && !(key == "startup" && data["startupError"].is_string())
            && !(key == "desktop" && self.state.busy());
        let payload = if matches!(key, "dialogAuto" | "dialogKeys" | "dialogs") {
            json!({"action":"dialogs",(key):!checked,
                "previous":{"dialogs":data["dialogs"],"dialogAuto":data["dialogAuto"],"dialogKeys":data["dialogKeys"]}})
        } else if key == "folderOpen" {
            json!({"action":key,"value":!checked,"previous":{"folderOpen":data[key]}})
        } else {
            json!({"action":key,"value":!checked})
        };
        self.switch(
            key,
            title,
            checked,
            enabled,
            Change::Background(payload),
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
        let main = card(p).child(row(name, hint, "\u{e91b}", controls, p));
        let can_edit = self.can_edit() && layout["revision"].is_u64() && !self.state.busy();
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
                    can_edit,
                    patch("hidden", json!(!hide)),
                    p,
                    cx,
                ),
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
                    can_edit,
                    patch("hideOnDoubleClick", json!(!dbl)),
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
            .child(note(t("在桌面空白处右键选择「映射文件夹」，用标签页整理多个文件夹。选中文件后按空格预览。",
                "Right-click the desktop and choose Map folder to organize folders in tabs. Select a file and press Space to preview it."),p).min_w_0().flex_1());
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
                allowed,
                change(!enabled),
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
                "点「取消」结束本次选择。按 F12 或点「使用系统窗口」可切回 Windows。",
                "Cancel ends the selection. Press F12 or choose “Use system dialog” to switch back to Windows.",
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
                "点「使用系统窗口」可切回 Windows。",
                "Choose “Use system dialog” to switch back to Windows.",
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
            previous: state.clone(),
        };
        let writable = direct_writable(info);
        let stale = writable && state["stale"] == true;
        let hint = if stale {
            t(
                "文件夹打开命令已过期。可绑定当前版本，或移除设置以还原。",
                "The folder command is out of date. Use this version or remove the setting to restore the previous behavior.",
            )
        } else {
            t(
                "直接打开普通文件夹，支持从浏览器等应用「在文件夹中显示」并选中文件。退出青屿后仍生效。",
                "Open regular folders and reveal files from supported apps directly in FileSkiff. Works even after quitting FileSkiff.",
            )
        };
        let controls = if stale {
            let button = |id: &'static str, label: &'static str, enable, cx: &mut Context<Self>| {
                let change = edit(enable);
                gpui_component::button::Button::new(id)
                    .label(label)
                    .outline()
                    .disabled(!self.can_edit())
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.page == Section::Integration {
                            s.run(Some(change.clone()), cx);
                        }
                    }))
            };
            div()
                .flex()
                .flex_none()
                .gap_1()
                .child(button(
                    "direct-repair",
                    t("绑定当前版本", "Use this version"),
                    true,
                    cx,
                ))
                .child(button("direct-remove", t("移除", "Remove"), false, cx))
                .into_any_element()
        } else {
            let enabled = state["enabled"] == true;
            self.switch(
                "direct-open",
                title,
                enabled,
                writable,
                edit(!enabled),
                p,
                cx,
            )
            .into_any_element()
        };
        let mut group = card(p).child(row(title, hint, "\u{e8da}", controls, p));
        let error = info["directError"].as_str().or_else(|| {
            (state["conflict"] == true).then(|| {
                t(
                    "已有其他程序设置了文件夹的打开方式，未作更改。",
                    "Another app manages folder opening. No changes were made.",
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
            .child(separator(p))
            .child(self.admin_folders_row(p, cx))
    }
    fn admin_folders_row(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let info = &self.state.shell;
        let state = &info["adminFolders"];
        let title = t("接收管理员应用的请求", "Accept requests from elevated apps");
        let hint = t(
            "允许以管理员身份运行的应用打开普通文件夹和定位文件。安装或移除组件需要 UAC 授权，青屿仍以普通权限运行。",
            "Apps running as administrator can open folders and locate files. Installing or removing the component requires UAC approval. FileSkiff keeps running with standard permissions.",
        );
        let edit = |enable| Change::AdminFolders {
            enable,
            previous: state.clone(),
        };
        let enabled = state["enabled"] == true;
        let installed = state["installed"] == true;
        let controls = if installed && !enabled && admin_folders_allowed(info, false) {
            let button = |id: &'static str, label: &'static str, enable, cx: &mut Context<Self>| {
                let change = edit(enable);
                gpui_component::button::Button::new(id)
                    .label(label)
                    .outline()
                    .disabled(!self.can_edit() || !admin_folders_allowed(info, enable))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if s.page == Section::Integration {
                            s.run(Some(change.clone()), cx);
                        }
                    }))
            };
            div()
                .flex()
                .flex_none()
                .gap_1()
                .child(button(
                    "admin-folders-repair",
                    t("修复", "Repair"),
                    true,
                    cx,
                ))
                .child(button(
                    "admin-folders-remove",
                    t("移除", "Remove"),
                    false,
                    cx,
                ))
                .into_any_element()
        } else {
            self.switch(
                "admin-folders",
                title,
                enabled,
                admin_folders_allowed(info, !enabled),
                edit(!enabled),
                p,
                cx,
            )
            .into_any_element()
        };
        let mut body = div()
            .flex()
            .flex_col()
            .flex_none()
            .child(row(title, hint, "\u{ea18}", controls, p));
        let error = info["adminFoldersError"].as_str().or_else(|| {
            (state["conflict"] == true).then(|| {
                t(
                    "无法验证青屿文件夹组件或其归属。",
                    "Could not verify the FileSkiff folder bridge or its owner.",
                )
            })
        });
        if let Some(text) = error {
            body = body.child(
                note(text.to_owned(), p)
                    .pl(px(28.))
                    .pb_3()
                    .text_color(p.danger),
            );
        } else if installed {
            body = body.child(
                note(
                    t(
                        "关闭文件夹直开后，本账户不再接收请求。已安装的组件可在此单独移除。",
                        "Turning off direct folder opening stops requests for this account. You can remove the installed component here.",
                    ),
                    p,
                )
                .pl(px(28.))
                .pb_3(),
            );
        } else if info["direct"]["enabled"] == false {
            body = body.child(
                note(
                    t(
                        "请先开启「用青屿直接打开文件夹」。",
                        "Turn on direct folder opening first.",
                    ),
                    p,
                )
                .pl(px(28.))
                .pb_3(),
            );
        }
        body
    }
    fn explorer_card(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let bg = &self.state.background;
        let mode = ExplorerMode::read(bg);
        let ready = bg["winE"].is_boolean() && bg["explorerLaunch"].is_boolean();
        let shortcut = mode != ExplorerMode::Off;
        let icon = mode == ExplorerMode::ShortcutAndIcon;
        let folders = bg["folderOpen"] == true || bg["folderOpenActive"] == true;
        let title = t("使用 Win+E 打开青屿", "Use Win+E to open FileSkiff");
        let win_e = row(
            title,
            t(
                "开启后，按 Win+E 即可打开青屿或唤回最近使用的窗口。",
                "Use Win+E to open FileSkiff or bring back your most recent window.",
            ),
            "\u{e765}",
            self.switch(
                "explorerLaunch",
                title,
                shortcut,
                ready,
                Change::Background(mode.toggled().edit(bg)),
                p,
                cx,
            ),
            p,
        );
        let expanded = self.show_compatibility;
        let label = t("兼容选项", "Compatibility options");
        let summary = match (folders, icon) {
            (false, false) => t("已关闭", "Off"),
            (true, false) => t("接收文件夹窗口", "Folder handoff"),
            (false, true) => t("资源管理器图标", "Explorer icon"),
            (true, true) => t("已开启 2 项", "2 enabled"),
        };
        let details = div()
            .id("compatibility-options")
            .role(Role::Button)
            .aria_label(label)
            .aria_expanded(expanded)
            .tab_index(0)
            .rounded_md()
            .cursor_pointer()
            .focus_visible(move |d| d.bg(p.soft))
            .hover(move |d| d.bg(p.over))
            .flex()
            .items_center()
            .gap(px(ROW_GAP))
            .py(px(11.))
            .text_size(px(13.))
            .child(
                glyph(if expanded { "\u{e70d}" } else { "\u{e76c}" })
                    .text_size(px(11.))
                    .w(px(ICON_SLOT))
                    .text_color(p.dim),
            )
            .child(label)
            .child(div().flex_1().min_w_0())
            .child(note(summary, p).when(folders || icon, |d| d.text_color(p.active)))
            .on_click(cx.listener(|s, _, _, cx| {
                s.show_compatibility = !s.show_compatibility;
                cx.notify();
            }));
        let mut group = card(p).child(win_e).child(separator(p)).child(details);
        if expanded {
            let transfer = t(
                "接收资源管理器窗口（兼容模式）",
                "File Explorer handoff (compatibility mode)",
            );
            let icon_title = t(
                "点击资源管理器图标时打开青屿",
                "Also handle the File Explorer icon",
            );
            let icon_note = if shortcut {
                t(
                    "仅接管图标新开的「主页」或「此电脑」。点击任务栏上已有的窗口仍会切回该窗口。",
                    "The icon opens FileSkiff for new Home or This PC windows. Clicking an existing window on the taskbar still restores it.",
                )
            } else {
                t("请先开启 Win+E。", "Enable Win+E first.")
            };
            let transfer_hint = t(
                "仅当旧软件强制打开资源管理器时需要。可能短暂显示原生窗口。日常使用建议关闭。",
                "For older apps that force File Explorer to open. An Explorer window may flash. Leave this off for everyday use.",
            );
            let enable_icon = self.switch(
                "explorer-icon-only",
                icon_title,
                icon,
                shortcut && ready,
                Change::Background(mode.toggle_icon().edit(bg)),
                p,
                cx,
            );
            group = group.child(
                div()
                    .pl(px(ICON_SLOT + ROW_GAP))
                    .flex()
                    .flex_col()
                    .flex_none()
                    .child(row(
                        transfer,
                        transfer_hint,
                        "",
                        self.standby_switch("folderOpen", transfer, p, cx),
                        p,
                    ))
                    .child(separator(p))
                    .child(row(icon_title, icon_note, "", enable_icon, p)),
            );
        }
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
    use super::{ExplorerMode, json, needs_retry};

    #[test]
    fn keep_the_shortcut_independent_until_the_icon_is_requested() {
        let bg = json!({"winE": true, "explorerLaunch": false});
        let mode = ExplorerMode::read(&bg);
        assert_eq!(mode, ExplorerMode::ShortcutOnly);
        assert_eq!(
            mode.toggled().edit(&bg),
            json!({"action":"explorerLaunch","value":false,"previous":bg})
        );
        assert_eq!(
            mode.toggle_icon().edit(&bg),
            json!({"action":"explorerLaunch","value":true,"previous":bg})
        );
    }

    #[test]
    fn a_shortcut_never_silently_enables_the_icon_or_directory_handoff() {
        let bg = json!({"winE": false, "explorerLaunch": false});
        let mode = ExplorerMode::read(&bg);
        assert_eq!(mode, ExplorerMode::Off);
        assert_eq!(mode.toggled(), ExplorerMode::ShortcutOnly);
        assert_eq!(mode.toggle_icon(), ExplorerMode::Off);
        assert_eq!(mode.toggled().toggled(), ExplorerMode::Off);
        assert_eq!(
            mode.toggled().edit(&bg),
            json!({"action":"winE","value":true,"previous":bg})
        );
        assert_eq!(mode.toggled().toggle_icon(), ExplorerMode::ShortcutAndIcon);
        assert_eq!(
            ExplorerMode::ShortcutAndIcon.toggle_icon(),
            ExplorerMode::ShortcutOnly
        );
    }

    #[test]
    fn paused_integrations_can_be_retried_or_turned_off() {
        assert!(!needs_retry(&json!({})));
        assert!(needs_retry(
            &json!({"folderOpen":true,"folderOpenActive":false})
        ));
        let bg = json!({"winE":true, "winEActive":true, "explorerLaunch":true, "explorerLaunchActive":false});
        assert!(needs_retry(&bg));
        assert_eq!(ExplorerMode::read(&bg).toggled(), ExplorerMode::Off);
        assert!(!needs_retry(
            &json!({"folderOpen":true,"folderOpenActive":true})
        ));
    }
}
