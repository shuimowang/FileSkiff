use super::super::{system_settings::Setup, view::action};
use super::*;

#[derive(Default)]
pub(super) struct Wizard {
    snapshot: Option<Setup>,
    path: bool,
    desktop: bool,
    token: u64,
}
impl Settings {
    pub(in super::super) fn show_welcome(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.change_page("welcome", w, cx);
        self.refresh_setup(cx);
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
        if self.busy(cx) || self.page != "welcome" {
            return;
        }
        let state = &self.wizard;
        let path = apply && state.path;
        let desktop = apply && state.desktop;
        let snapshot = state.snapshot.clone();
        let roots = self.roots.clone();
        let storage = self.storage.clone();
        self.pending = true;
        self.error.clear();
        let task = cx.background_spawn(async move {
            if let Some(setup) = snapshot {
                setup.apply(desktop, path)?;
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
        for (key, title, hint, status, proposed) in [
            (
                "welcome-desktop",
                t("启用青屿桌面", "Enable FileSkiff desktop"),
                t(
                    "保留壁纸，在桌面上分组整理、拖放和预览文件。",
                    "Keep your wallpaper and put folders on your desktop to drag, drop and preview files.",
                ),
                snap.and_then(|s| s.desktop),
                self.wizard.desktop,
            ),
            (
                "welcome-path",
                t("将 fileskiff 加入用户 PATH", "Add fileskiff to your PATH"),
                t(
                    "重新打开终端后，即可在任意目录运行 fileskiff。",
                    "Reopen your terminal to run fileskiff from any folder.",
                ),
                snap.and_then(|s| s.path),
                self.wizard.path,
            ),
        ] {
            let enabled = status == Some(false) && !busy;
            let text = if snap.is_none() {
                t("正在读取状态…", "Reading status…")
            } else {
                match status {
                    Some(false) => hint,
                    Some(true) => t("已启用", "Enabled"),
                    None if !self.roots.is_empty() => t(
                        "独立索引范围内仅可查看，此处不会更改 Windows 或后台设置。",
                        "System and background settings are read-only in a separate index scope.",
                    ),
                    None => t(
                        "请在设置中检查当前状态。",
                        "Review the current status in Settings.",
                    ),
                }
            };
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .border_b_1()
                    .border_color(p.edge)
                    .child(
                        glyph(if key == "welcome-desktop" {
                            "\u{e7f4}"
                        } else {
                            "\u{e756}"
                        })
                        .text_color(p.active),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().font_weight(FontWeight::MEDIUM).child(title))
                            .child(div().text_color(p.dim).text_size(px(12.)).child(text)),
                    )
                    .child(
                        Switch::new(key)
                            .checked(status == Some(true) || proposed)
                            .color(p.active)
                            .disabled(!enabled)
                            .accessibility_label(title)
                            .on_change(cx.listener(move |s, val: &bool, _, cx| {
                                if !enabled {
                                    return;
                                }
                                if key == "welcome-desktop" {
                                    s.wizard.desktop = *val
                                } else {
                                    s.wizard.path = *val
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
                            .bg(p.panel)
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
                    .when(busy, |d| d.opacity(0.55))
                    .on_click(cx.listener(|s, _, _, cx| s.finish_setup(true, cx))),
            )
    }
}
