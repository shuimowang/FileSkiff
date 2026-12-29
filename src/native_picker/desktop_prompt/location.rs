use super::*;
use crate::weather::{self, Place};

// Typing is local. Only submitting a name contacts the place search
// service. Confirmation is separate so two similarly named cities cannot
// silently replace an existing location.
pub(super) struct Picker {
    input: Entity<InputState>,
    p: Palette,
    choices: Vec<Place>,
    cursor: usize,
    status: Option<&'static str>,
    loading: bool,
    editing: bool,
}
impl Picker {
    pub(super) fn new(
        request: Request,
        dark: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let end = request.initial.len();
        let hint = t(
            "城市、区县或纬度,经度",
            "City, district or latitude,longitude",
        );
        let input = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(hint)
                .default_value(request.initial)
        });
        cx.subscribe_in(&input, w, |s, _, e, _, cx| {
            if matches!(e, InputEvent::Change) {
                s.choices.clear();
                s.cursor = 0;
                s.status = None;
                cx.notify();
            }
        })
        .detach();
        input.update(cx, |v, cx| {
            v.focus(w, cx);
            v.set_selected_range(0..end, cx);
        });
        Self {
            input,
            p: Palette::new(dark),
            choices: vec![],
            cursor: 0,
            status: None,
            loading: false,
            editing: end > 0,
        }
    }
    fn accept(&self) {
        if !self.loading
            && let Some(place) = self.choices.get(self.cursor)
        {
            answer(json!({"value":place}))
        }
    }
    fn search(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let query = self.input.read(cx).value().to_string();
        self.choices.clear();
        self.cursor = 0;
        self.status = None;
        if query.trim().chars().count() < 2 {
            self.status = Some(t("请至少输入两个字符。", "Enter at least two characters."));
            cx.notify();
            return;
        }
        self.loading = true;
        cx.notify();
        let lang = crate::i18n::tag();
        let task = cx.background_executor().spawn(async move {
            let result = weather::lookup(&query, lang);
            (query, result)
        });
        cx.spawn(async move |this, cx| {
            let (query, reply) = task.await;
            let _ = this.update(cx, |s, cx| {
                s.loading = false;
                if s.input.read(cx).value().as_ref() == query.as_str() {
                    match reply {
                        Ok(places) if !places.is_empty() => s.choices = places,
                        Ok(_) => {
                            s.status = Some(t(
                                "没有找到地点。请试试拼音或经纬度。",
                                "No matches. Try a different spelling or coordinates.",
                            ))
                        }
                        Err(e) => s.status = Some(e.text()),
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.input.read(cx).is_composing() {
            return;
        }
        let len = self.choices.len();
        let key = e.keystroke.key.as_str();
        match key {
            "escape" => reply(None),
            "up" | "down" if len > 0 => {
                self.cursor = (self.cursor + if key == "up" { len - 1 } else { 1 }) % len;
                cx.notify()
            }
            "enter" if self.input.read(cx).focus_handle(cx).is_focused(w) => {
                if !e.is_held {
                    if len == 0 {
                        self.search(cx)
                    } else {
                        self.accept()
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        w.prevent_default();
    }
}
impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.p;
        let empty = self.choices.is_empty();
        let mut rows = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_0p5()
            .overflow_hidden();
        if empty {
            let text = if self.loading {
                t("正在查找地点…", "Looking up locations…")
            } else {
                self.status.unwrap_or_else(|| {
                    t(
                        "输入地名后按 Enter 搜索",
                        "Enter a place and press Enter to search",
                    )
                })
            };
            rows = rows
                .justify_center()
                .items_center()
                .gap_2()
                .child(
                    glyph(if self.status.is_some() {
                        "\u{e946}"
                    } else {
                        "\u{e707}"
                    })
                    .text_size(px(24.))
                    .text_color(p.active),
                )
                .child(
                    div()
                        .text_color(if self.status.is_some() {
                            p.danger
                        } else {
                            p.ink
                        })
                        .child(text),
                )
                .when(!self.loading, |r| {
                    r.child(
                        div()
                            .text_color(p.dim)
                            .text_size(px(appearance::META))
                            .child(t(
                                "示例　杭州、Tokyo 或 30.27, 120.15",
                                "Examples   Berlin, Tokyo or 30.27, 120.15",
                            )),
                    )
                });
        } else {
            for (i, item) in self.choices.iter().enumerate() {
                let selected = self.cursor == i;
                let coords = item.coordinates();
                let label = format!("{}  {}  {}", item.name, item.area, coords);
                rows = rows.child(
                    div()
                        .id(("weather-city", i))
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .tooltip(view::hint(label, ""))
                        .flex()
                        .items_center()
                        .flex_none()
                        .gap_2()
                        .px_3()
                        .h(px(40.))
                        .rounded_md()
                        .when(selected, |r| r.bg(p.selected))
                        .when(!selected, |r| r.hover(move |d| d.bg(p.over)))
                        .child(
                            glyph(if selected { "\u{e73e}" } else { "\u{e707}" })
                                .text_color(if selected { p.active } else { p.subtle }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .flex_1()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .min_w_0()
                                        .max_w(px(174.))
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(item.name.clone()),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(p.dim)
                                        .text_size(px(appearance::META))
                                        .child(item.area.clone()),
                                ),
                        )
                        .when(!item.area.is_empty(), |r| {
                            r.child(
                                div()
                                    .flex_none()
                                    .text_color(p.subtle)
                                    .text_size(px(appearance::META))
                                    .child(coords),
                            )
                        })
                        .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                            s.cursor = i;
                            s.input.update(cx, |v, cx| v.focus(w, cx));
                            cx.notify();
                            if e.click_count() == 2 {
                                s.accept()
                            }
                        })),
                );
            }
        }
        let label = if self.editing {
            t("应用", "Apply")
        } else {
            t("添加", "Add")
        };
        let title = t("城市或地区", "City or region");
        div().id("weather-location").size_full().flex().flex_col()
            .bg(p.bg).text_color(p.ink).font(appearance::interface_font())
            .text_size(px(appearance::BODY)).line_height(px(appearance::LINE))
            .capture_key_down(cx.listener(Self::key))
            .child(div().flex().flex_col().flex_1().min_h_0().px_5().pt_4().pb_2().gap_2()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().flex().items_center().gap_2()
                    .child(div().id("city-query").flex_1().min_w_0().aria_label(title).child(view::field(Input::new(&self.input),p)))
                    .child(action("find-place",t("搜索","Search"),p,empty)
                        .when(self.loading,|d|d.opacity(0.5))
                        .when(!self.loading,|d|d.tab_index(0).focus_visible(move|d|d.border_color(p.active))
                            .on_click(cx.listener(|s,_,w,cx|{s.input.update(cx,|v,cx|v.focus(w,cx));s.search(cx)})))))
                .child(rows)
                .child(div().text_color(p.dim).text_size(px(appearance::META)).line_height(px(17.)).line_clamp(3)
                    .child(t("搜索时将地名发给 Open-Meteo（地名数据来自 GeoNames）。添加后仅按所选坐标获取天气。","Open-Meteo receives your search text (place data by GeoNames). Forecasts use only the selected coordinates."))))
            .child(div().flex_none().h(px(58.)).flex().items_center().justify_end().gap_2().px_5().border_t_1().border_color(p.edge).bg(p.panel)
                .when(!empty,|d|d.child(div().flex_1().text_color(p.dim).text_size(px(appearance::META))
                    .child(t("↑ ↓ 选择，Enter 确认","↑ ↓ to choose, Enter to confirm"))))
                .child(action("cancel",t("取消","Cancel"),p,false).tab_index(0).focus_visible(move|d|d.border_color(p.active))
                        .min_w(px(78.)).on_click(|_,_,_| reply(None)))
                .child(action("confirm",label,p,!empty).min_w(px(78.)).when(empty,|d|d.opacity(0.46))
                    .when(!empty,|d|d.tab_index(0).focus_visible(move|d|d.border_color(p.ink)).on_click(cx.listener(|s,_,_,_|s.accept())))))
    }
}
