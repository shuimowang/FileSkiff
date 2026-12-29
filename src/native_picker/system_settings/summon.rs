//! Edit the single system-wide widget shortcut at its point of use. No
//! keyboard listener is installed in the settings UI.
use super::{pages::row, *};
use crate::widget_shortcut::{self, RECOMMENDED};

impl SystemSettings {
    fn save_widget_key(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.page != Section::Desktop
            || !self.can_edit()
            || self.state.background["desktop"] != true
        {
            return;
        }
        let result = widget_shortcut::parse(text).and_then(|_| {
            if !text.is_empty()
                && cx
                    .try_global::<keys::Keymap>()
                    .is_some_and(|map| map.uses_chord(text))
            {
                Err(t(
                    "青屿已使用这个快捷键，请换一个。",
                    "FileSkiff already uses this shortcut. Choose another.",
                )
                .into())
            } else {
                Ok(())
            }
        });
        if let Err(e) = result {
            self.widget_error = Some(e);
            cx.notify();
            return;
        }
        self.capturing_widget = false;
        self.run(Some(Change::Layout(json!({"action":"set","revision":self.state.desktop["revision"],"widgetShortcut":text}))),cx)
    }

    pub(in super::super) fn widget_key(
        &mut self,
        event: &KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.page != Section::Desktop || !self.capturing_widget {
            return false;
        }
        match event.keystroke.key.as_str() {
            "escape" | "tab" => {
                self.capturing_widget = false;
                self.widget_error = None;
                cx.notify();
            }
            "backspace" | "delete" => self.save_widget_key("", cx),
            _ => match keys::record(event) {
                Ok(Some(s)) => self.save_widget_key(&s, cx),
                Err(e) => {
                    self.widget_error = Some(e);
                    cx.notify()
                }
                Ok(None) => {}
            },
        }
        true
    }

    pub(super) fn widget_shortcut(&self, enabled: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let name = t("临时唤出桌面组件", "Bring widgets to the front");
        let raw = self.state.desktop["widgetShortcut"]
            .as_str()
            .unwrap_or_default();
        let recording = self.capturing_widget;
        let unavailable = self.state.desktop["shortcutRegistered"] == false;
        let help = if recording {
            t(
                "按下新的组合键，Esc 取消，退格键清除。",
                "Press a shortcut. Esc cancels and Backspace clears it.",
            )
        } else if self.state.desktop["windowCount"] == 0 {
            t(
                "先在桌面添加组件或固定搜索，再从其他应用唤出。",
                "Add a desktop widget or pin a search first, then bring it to the front.",
            )
        } else {
            t(
                "在其他应用中唤出组件。拖出文件或按 Esc 后自动收起。",
                "Show widgets over the current app. Drag files out or press Esc to dismiss.",
            )
        };
        let mut buttons = div().flex().items_center().gap_1p5().flex_none();
        let recommended = raw.is_empty() && !recording;
        let record_label = t("自定义", "Customize");
        let label = if recording {
            t("请按快捷键…", "Press shortcut…")
        } else if recommended {
            record_label
        } else {
            raw
        };
        if recommended {
            let mut use_key = action("widget-shortcut-default", RECOMMENDED, p, false)
                .aria_label(t("启用 Ctrl+Alt+Space", "Use Ctrl+Alt+Space"))
                .tooltip(view::fixed_hint(
                    t("使用推荐的快捷键", "Use suggested shortcut"),
                    RECOMMENDED,
                ));
            if enabled {
                use_key = use_key
                    .tab_index(0)
                    .focus_visible(move |d| d.bg(p.soft))
                    .on_click(cx.listener(|s, _, _, cx| s.save_widget_key(RECOMMENDED, cx)));
            } else {
                use_key = use_key.opacity(0.48)
            }
            buttons = buttons.child(use_key);
        }
        let mut button = div()
            .id("widget-shortcut-record")
            .role(Role::Button)
            .aria_label(t("修改组件快捷键", "Change widget shortcut"))
            .tooltip(view::hint(
                t("修改组件快捷键", "Change widget shortcut"),
                "",
            ))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(px(30.))
            .px_2p5()
            .rounded_md()
            .border_1()
            .border_color(if recording { p.active } else { p.edge })
            .bg(if recording { p.soft } else { p.field })
            .text_size(px(13.))
            .text_color(if recording { p.active } else { p.ink })
            .child(label.to_owned());
        if enabled {
            button = button
                .tab_index(0)
                .focus_visible(move |d| d.border_color(p.active))
                .hover(move |d| d.bg(p.over))
                .on_click(cx.listener(|s, _, _, cx| {
                    s.capturing_widget = !s.capturing_widget;
                    s.widget_error = None;
                    cx.notify();
                }));
        } else {
            button = button.opacity(0.48)
        }
        buttons = buttons.child(button);
        if !raw.is_empty() && !recording {
            let clear = t("清除快捷键", "Clear shortcut");
            let remove = icon_button("widget-shortcut-clear", "\u{e711}", p)
                .aria_label(clear)
                .role(Role::Button)
                .tooltip(view::hint(clear, ""))
                .when(enabled, |d| {
                    d.tab_index(0)
                        .focus_visible(move |d| d.bg(p.soft))
                        .on_click(cx.listener(|s, _, _, cx| s.save_widget_key("", cx)))
                })
                .when(!enabled, |d| d.opacity(0.45));
            buttons = buttons.child(remove);
        }
        let control = self.focus_rows.track("widget-shortcut", buttons, cx);
        let error = self
            .widget_error
            .clone()
            .or_else(|| (unavailable && !recording && enabled).then(widget_shortcut::conflict));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .child(row(name, help, "\u{e765}", control, p))
            .when_some(error, |d, error| {
                d.child(
                    super::super::settings::note(error, p)
                        .text_color(p.danger)
                        .pb_2(),
                )
            })
            .when(recording, |d| {
                d.on_mouse_down_out(cx.listener(|s, _, _, cx| {
                    s.capturing_widget = false;
                    s.widget_error = None;
                    cx.notify();
                }))
            })
    }
}
