use super::super::{
    system_settings::{Setup, SetupOption},
    view::action,
};
use super::*;

#[derive(Default)]
pub(super) struct Wizard {
    snapshot: Option<Setup>,
    selected: BTreeSet<SetupOption>,
    token: u64,
}
impl Settings {
    pub(in super::super) fn show_welcome(
        &mut self,
        wait_for_launcher: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_page("welcome", w, cx);
        if !wait_for_launcher {
            self.refresh_setup(cx);
        }
    }

    pub(in super::super) fn launcher_ready(&mut self, cx: &mut Context<Self>) {
        // A replay or an independent launch already started its read. Do
        // not reset a choice the user has made while the tray was starting.
        if self.page == "welcome" && self.wizard.token == 0 && !self.close_pending {
            self.refresh_setup(cx);
        }
    }
    fn refresh_setup(&mut self, cx: &mut Context<Self>) {
        let setup = self.system.read(cx).setup();
        let token = self.wizard.token.wrapping_add(1);
        self.wizard = Wizard {
            token,
            ..Default::default()
        };
        let task = cx.background_spawn(async move { setup.read() });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.page == "welcome" && s.wizard.token == token {
                    s.wizard.snapshot = Some(data);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn finish_setup(&mut self, apply: bool, cx: &mut Context<Self>) {
        if self.busy(cx) || self.page != "welcome" || (apply && self.wizard.snapshot.is_none()) {
            return;
        }
        let state = &self.wizard;
        let snapshot = if apply { state.snapshot.clone() } else { None };
        let selected = state.selected.clone();
        let roots = self.roots.clone();
        let storage = self.storage.clone();
        self.pending = true;
        self.error.clear();
        let task = cx.background_spawn(async move {
            if let Some(setup) = snapshot {
                setup.apply(&selected)?;
            }
            edit(storage, &roots, Some(("setupPending", json!(false))))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.pending = false;
                s.close_pending = false;
                match result {
                    Ok(_) => cx.emit(Event::Close),
                    Err(e) if apply => {
                        s.error = e;
                        s.refresh_setup(cx);
                    }
                    Err(_) => cx.emit(Event::Close),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn wizard(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let snap = self.wizard.snapshot.as_ref();
        let busy = self.busy(cx);
        let mut rows = card(p);
        let entries = [
            (
                SetupOption::Direct,
                "welcome-direct",
                "\u{e8da}",
                t("用青屿直接打开文件夹", "Open folders directly in FileSkiff"),
                t(
                    "从其他应用打开文件夹或定位文件。开启时需要管理员授权。",
                    "Open folders or locate files from other apps. Requires administrator approval.",
                ),
            ),
            (
                SetupOption::Dialogs,
                "welcome-dialogs",
                "\u{e8b7}",
                t("用青屿选择文件", "Choose with FileSkiff"),
                t(
                    "在支持的应用中使用青屿打开文件、另存为或选择文件夹。",
                    "Use FileSkiff for Open, Save As and folder dialogs in supported apps.",
                ),
            ),
            (
                SetupOption::Desktop,
                "welcome-desktop",
                "\u{e7f4}",
                t("启用青屿桌面", "Enable FileSkiff desktop"),
                t(
                    "保留壁纸，在桌面上分组整理、拖放和预览文件。",
                    "Keep your wallpaper and put folders on your desktop to drag, drop and preview files.",
                ),
            ),
            (
                SetupOption::Path,
                "welcome-path",
                "\u{e756}",
                t("将 fileskiff 加入用户 PATH", "Add fileskiff to your PATH"),
                t(
                    "重新打开终端后，即可在任意目录运行 fileskiff。",
                    "Reopen your terminal to run fileskiff from any folder.",
                ),
            ),
        ];
        for (index, (item, key, icon, title, hint)) in entries.into_iter().enumerate() {
            let status = snap.and_then(|s| s.status(item));
            let enabled = status == Some(false) && !busy;
            let text = if snap.is_none() {
                t("正在读取状态…", "Reading status…")
            } else if status.is_some() {
                hint
            } else if !self.roots.is_empty() {
                t(
                    "独立索引范围内仅可查看，此处不会更改 Windows 或后台设置。",
                    "System and background settings are read-only in a separate index scope.",
                )
            } else {
                t(
                    "请在设置中检查当前状态。",
                    "Review the current status in Settings.",
                )
            };
            rows = rows.child(
                self.focus_rows
                    .track(key, preference_row(p, index > 0).py(px(7.)), cx)
                    .child(glyph(icon).text_color(p.active))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(title)
                            .child(note(text, p)),
                    )
                    .when(status == Some(true), |r| {
                        r.child(note(t("已启用", "Enabled"), p).flex_none())
                    })
                    .child(
                        Switch::new(key)
                            .checked(status == Some(true) || self.wizard.selected.contains(&item))
                            .color(p.active)
                            .disabled(!enabled)
                            .accessibility_label(title)
                            .on_change(cx.listener(move |s, val: &bool, _, cx| {
                                if s.busy(cx)
                                    || s.wizard.snapshot.as_ref().and_then(|v| v.status(item))
                                        != Some(false)
                                {
                                    return;
                                }
                                if *val {
                                    s.wizard.selected.insert(item);
                                } else {
                                    s.wizard.selected.remove(&item);
                                }
                                cx.notify();
                            })),
                    ),
            );
        }
        let mut hints = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .text_size(px(12.))
            .text_color(p.dim);
        for (key, name) in [
            ("Ctrl+F", t("全盘搜索", "Search all drives")),
            (t("空格", "Space"), t("预览文件", "Preview files")),
            ("Ctrl+D", t("收藏当前目录", "Save folder to favorites")),
        ] {
            let key = keys::caption(cx, keys::Scope::Main, key);
            if key.is_empty() {
                continue;
            }
            hints = hints.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .bg(p.group)
                            .rounded_md()
                            .px_2()
                            .py_1()
                            .text_color(p.ink)
                            .child(key),
                    )
                    .child(name),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(self.general(p, cx))
            .child(rows)
            .child(hints)
    }
    pub(super) fn welcome_buttons(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let busy = self.busy(cx);
        div()
            .flex()
            .justify_end()
            .items_center()
            .gap_2()
            .p_3()
            .border_t_1()
            .border_color(p.edge)
            .child(
                action("setup-skip", t("跳过", "Skip"), p, false)
                    .when(busy, |d| d.opacity(0.55))
                    .on_click(cx.listener(|s, _, _, cx| s.finish_setup(false, cx))),
            )
            .child(
                action("setup-start", t("开始使用", "Get started"), p, true)
                    .when(busy || self.wizard.snapshot.is_none(), |d| d.opacity(0.55))
                    .on_click(cx.listener(|s, _, _, cx| s.finish_setup(true, cx))),
            )
    }
}
