//! Compact single-select fields shared by General and the setup guide.
use super::*;
use gpui_component::ElementExt;

// Keep the English label readable at the same type size as the other
// fields. Popup placement uses the measured trigger, including DPI rounding.
fn field_width() -> f32 {
    if crate::i18n::tag() == "en" {
        226.
    } else {
        204.
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Language,
    Startup,
}

type Item = (&'static str, &'static str);

impl Field {
    fn key(self) -> &'static str {
        match self {
            Self::Language => "language",
            Self::Startup => "startupWindow",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Language => t("语言", "Language"),
            Self::Startup => t("启动时的窗口状态", "Window state on startup"),
        }
    }

    fn items(self) -> Vec<Item> {
        match self {
            Self::Language => vec![
                ("system", t("跟随系统", "System")),
                ("zh-CN", "简体中文"),
                ("zh-TW", "繁體中文"),
                ("en", "English"),
                ("ja", "日本語"),
                ("ko", "한국어"),
            ],
            Self::Startup => vec![
                (
                    "remember",
                    t("记住上次的窗口状态", "Remember last window state"),
                ),
                ("maximized", t("最大化", "Maximized")),
                ("centered", t("默认大小并居中", "Default size, centered")),
            ],
        }
    }

    fn selected(self, options: &Options) -> &'static str {
        match self {
            Self::Language => options.language,
            Self::Startup => options.startup_window,
        }
    }
}

pub(super) struct Choices {
    focus: [FocusHandle; 2],
    bounds: [Bounds<Pixels>; 2],
    // Keyboard navigation changes the cursor only. The check mark always
    // represents the last value that was successfully written to disk.
    open: Option<(Field, usize)>,
}

impl Choices {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            // Match the switches' default tab index so visual order wins.
            focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            bounds: Default::default(),
            open: None,
        }
    }

    pub(super) fn dismiss(&mut self) -> bool {
        self.open.take().is_some()
    }
}

impl Settings {
    fn pick(&mut self, field: Field, value: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        self.choices.dismiss();
        self.choices.focus[field as usize].focus(w, cx);
        if field.selected(&self.options) != value {
            self.request(Some((field.key(), json!(value))), w, cx);
        }
        cx.notify();
    }

    pub(super) fn choice_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let k = &e.keystroke;
        if !matches!(self.page, "general" | "welcome")
            || k.modifiers.control
            || k.modifiers.platform
        {
            return false;
        }
        let focused = [Field::Language, Field::Startup]
            .into_iter()
            .find(|f| self.choices.focus[*f as usize].is_focused(w));
        if k.key == "tab" {
            if self.choices.dismiss() {
                cx.notify();
            }
            if self.focus.is_focused(w) && !k.modifiers.shift {
                self.choices.focus[0].focus(w, cx);
                return true;
            }
            return false;
        }
        match self.choices.open {
            Some((field, cursor)) => {
                let items = field.items();
                let n = items.len();
                let next = match k.key.as_str() {
                    "escape" | "f4" => None,
                    "up" => Some((cursor + n - 1) % n),
                    "down" => Some((cursor + 1) % n),
                    "home" => Some(0),
                    "end" => Some(n - 1),
                    "enter" | "space" => {
                        if !e.is_held {
                            self.pick(field, items[cursor].0, w, cx);
                        }
                        return true;
                    }
                    _ => return false,
                };
                self.choices.open = next.map(|i| (field, i));
            }
            None => {
                let Some(field) = focused else { return false };
                if !matches!(k.key.as_str(), "space" | "enter" | "up" | "down" | "f4") {
                    return false;
                }
                if !self.pending && !e.is_held {
                    let selected = field.selected(&self.options);
                    let i = field
                        .items()
                        .iter()
                        .position(|item| item.0 == selected)
                        .unwrap_or(0);
                    self.choices.open = Some((field, i));
                }
            }
        }
        cx.notify();
        true
    }

    pub(super) fn choice_row(&self, field: Field, p: Palette, cx: &mut Context<Self>) -> Div {
        let index = field as usize;
        let active = self.choices.open.is_some_and(|(key, _)| key == field);
        let items = field.items();
        let selected = items
            .iter()
            .position(|item| item.0 == field.selected(&self.options))
            .unwrap_or(0);
        let label = items[selected].1;
        let owner = cx.entity();
        let trigger = div()
            .id(field.key())
            .relative()
            .track_focus(&self.choices.focus[index])
            .role(Role::ComboBox)
            .aria_label(field.title())
            .aria_value(label)
            .aria_expanded(active)
            .flex_none()
            .w(px(field_width()))
            .max_w(relative(0.62))
            .h(px(CONTROL))
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(if active { p.active } else { p.edge })
            .bg(p.field)
            .text_color(p.ink)
            .text_size(px(BODY))
            .focus_visible(move |d| d.border_color(p.active))
            .on_prepaint(move |bounds, _, cx| {
                owner.update(cx, |s, _| s.choices.bounds[index] = bounds);
            })
            .when(self.pending, |d| d.opacity(0.65))
            .when(!self.pending, |d| {
                d.cursor_pointer()
                    .hover(move |d| d.bg(p.over))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.choices.focus[index].focus(w, cx);
                        s.choices.open = (!active).then_some((field, selected));
                        cx.notify();
                    }))
            })
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                glyph(if active { "\u{e70e}" } else { "\u{e70d}" })
                    .text_size(px(11.))
                    .text_color(if active { p.active } else { p.dim }),
            );
        preference_row(p, field == Field::Startup)
            .child(div().flex_1().min_w_0().child(field.title()))
            .child(trigger)
    }

    pub(super) fn choice_popup(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (field, cursor) = self.choices.open?;
        let bounds = self.choices.bounds[field as usize];
        let mut panel = div()
            .id("setting-choices")
            .role(Role::ListBox)
            .aria_label(field.title())
            .occlude()
            .flex()
            .flex_col()
            .w(bounds.size.width.max(px(field_width())))
            .p_1()
            .border_1()
            .border_color(p.edge)
            .rounded_lg()
            .shadow_lg()
            .text_size(px(BODY))
            .text_color(p.ink)
            .bg(p.bg)
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(move |s, ev: &MouseDownEvent, _, cx| {
                if !bounds.contains(&ev.position) && s.choices.dismiss() {
                    cx.notify();
                }
            }));
        for (i, (value, label)) in field.items().into_iter().enumerate() {
            let checked = field.selected(&self.options) == value;
            let row = div()
                .id(("choice-option", i))
                .role(Role::ListBoxOption)
                .aria_selected(checked)
                .aria_label(label)
                .cursor_pointer()
                .flex()
                .items_center()
                .h(px(CONTROL))
                .px_2()
                .gap_2()
                .rounded_md()
                .when(checked, |d| d.text_color(p.active))
                .when(i == cursor, |d| d.bg(p.soft))
                .hover(move |d| d.bg(if checked { p.soft } else { p.over }))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(checked, |d| d.child(glyph("\u{e73e}").text_size(px(BODY))))
                .on_click(cx.listener(move |s, _, w, cx| {
                    cx.stop_propagation();
                    s.pick(field, value, w, cx);
                }));
            panel = panel.child(row);
        }
        let menu = anchored()
            .anchor(Anchor::TopRight)
            .attach(bounds, Anchor::BottomRight)
            .offset(point(px(0.), px(4.)))
            .snap_to_window_with_margin(px(6.))
            .child(panel);
        Some(deferred(menu).with_priority(4).into_any_element())
    }
}
