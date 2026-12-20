//! Native command help consumes the same localized catalog as --help.
use super::super::view::action;
use super::*;
use gpui_component::scroll::Scrollbar;

pub(super) struct Commands {
    query: Entity<InputState>,
    list: ScrollHandle,
    detail: ScrollHandle,
    topics: Vec<(String, Value)>,
    selected: Option<usize>,
    copied: Option<usize>,
    dark: bool,
}
fn text(row: &Value, key: &str) -> String {
    row[key].as_str().unwrap_or_default().to_owned()
}
fn values(row: &Value, key: &str) -> Vec<String> {
    row[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}
fn topics() -> Vec<(String, Value)> {
    let mut out = vec![];
    let mut catalog = crate::automation::help_catalog();
    for group in catalog["groups"].as_array_mut().into_iter().flatten() {
        let name = text(group, "title");
        for topic in group["topics"].as_array_mut().into_iter().flatten() {
            out.push((name.clone(), topic.take()));
        }
    }
    out
}
fn matches(group: &str, topic: &Value, raw: &str) -> bool {
    let data = format!(
        "{group} --{} {} {} {} {}",
        text(topic, "name"),
        text(topic, "args"),
        text(topic, "summary"),
        values(topic, "aliases").join(" "),
        values(topic, "examples").join(" ")
    )
    .to_lowercase();
    raw.split_whitespace()
        .all(|s| data.contains(&s.to_lowercase()))
}
impl Commands {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            InputState::new(w, cx)
                .placeholder(t("搜索命令或用途", "Search commands or descriptions"))
        });
        cx.subscribe_in(&query, w, |s, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                s.list.set_offset(Default::default());
                s.detail.set_offset(Default::default());
                s.selected = None;
                s.copied = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            query,
            list: ScrollHandle::new(),
            detail: ScrollHandle::new(),
            topics: vec![],
            selected: None,
            copied: None,
            dark: false,
        }
    }
    pub(super) fn select(&mut self, dark: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.dark = dark;
        self.topics = topics();
        self.copied = None;
        self.query.update(cx, |s, cx| {
            s.focus(w, cx);
            s.select_all(w, cx)
        });
        cx.notify();
    }
    pub(super) fn show_topic(
        &mut self,
        topic: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.query.update(cx, |i, cx| {
            i.set_value(format!("--{topic}"), w, cx);
            i.select_all(w, cx)
        });
        self.list.set_offset(Default::default());
        self.detail.set_offset(Default::default());
        cx.notify();
    }
    fn command(&self, index: usize, command: String, p: Palette, cx: &mut Context<Self>) -> Div {
        let done = self.copied == Some(index);
        div()
            .flex()
            .gap_2()
            .p_2()
            .bg(p.bg)
            .items_center()
            .rounded_md()
            .flex_none()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family("Consolas")
                    .text_size(px(12.5))
                    .when(command.starts_with("fileskiff "), |d| {
                        d.flex()
                            .flex_wrap()
                            .gap_1()
                            .children(command.split_ascii_whitespace().map(|part| {
                                div().flex_none().max_w(relative(1.)).child(part.to_owned())
                            }))
                    })
                    .when(!command.starts_with("fileskiff "), |d| {
                        d.child(command.clone())
                    }),
            )
            .child(
                div()
                    .id(("copy-example", index))
                    .flex_none()
                    .cursor_pointer()
                    .rounded_md()
                    .p_1()
                    .text_color(p.active)
                    .hover(move |d| d.bg(p.over))
                    .child(glyph(if done { "\u{e73e}" } else { "\u{e8c8}" }))
                    .tooltip(move |w, cx| {
                        Tooltip::new(if done {
                            t("已复制", "Copied")
                        } else {
                            t("复制", "Copy")
                        })
                        .build(w, cx)
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                        s.copied = Some(index);
                        cx.notify()
                    })),
            )
    }
    fn reference(&self, topic: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let name = text(topic, "name");
        let heading = if name == "errors" {
            "--help errors".to_owned()
        } else {
            format!("--{name} {}", text(topic, "args"))
        };
        let mut content = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_2()
            .text_size(px(13.))
            .line_height(px(19.))
            .p_3()
            .child(
                div()
                    .font_family("Consolas")
                    .text_color(p.active)
                    .text_size(px(15.))
                    .child(heading),
            )
            .child(text(topic, "summary"));
        for variation in topic["variants"].as_array().into_iter().flatten() {
            content = content.child(format!(
                "{}  ·  {}",
                text(variation, "syntax"),
                text(variation, "summary")
            ));
        }
        for note in values(topic, "notes") {
            content = content.child(div().text_color(p.dim).child(note));
        }
        for (key, label) in [
            ("pairs", t("可组合", "Can combine with")),
            ("conflicts", t("互斥", "Conflicts with")),
        ] {
            let values = values(topic, key);
            if !values.is_empty() {
                content = content
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .children(values.into_iter().map(|item| {
                                div()
                                    .flex_none()
                                    .rounded_md()
                                    .bg(p.bg)
                                    .px_2()
                                    .py(px(2.))
                                    .font_family("Consolas")
                                    .text_size(px(12.))
                                    .child(item)
                            })),
                    );
            }
        }
        for (i, example) in values(topic, "examples").into_iter().enumerate() {
            if i == 0 {
                content = content.child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("命令示例", "Command examples")),
                );
            }
            content = content.child(self.command(i, example, p, cx));
        }
        let result = text(topic, "result");
        if !result.is_empty() {
            content = content
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("返回结果", "Result")),
                )
                .child(result);
        }
        let sample = text(topic, "sample");
        if !sample.is_empty() {
            content = content.child(self.command(usize::MAX, sample, p, cx));
        }
        for err in topic["errors"].as_array().into_iter().flatten() {
            content = content.child(format!(
                "{}  ·  {}   {}",
                err["code"],
                text(err, "key"),
                text(err, "description")
            ));
        }
        content
    }
}
impl Render for Commands {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let query = self.query.read(cx).value();
        let ids = self
            .topics
            .iter()
            .enumerate()
            .filter_map(|(i, (group, topic))| matches(group, topic, &query).then_some(i))
            .collect::<Vec<_>>();
        let exact = query.trim().trim_start_matches('-');
        let preferred = ids
            .iter()
            .copied()
            .find(|i| text(&self.topics[*i].1, "name").eq_ignore_ascii_case(exact));
        let selected = self
            .selected
            .filter(|i| ids.contains(i))
            .or(preferred)
            .or_else(|| ids.first().copied());
        let mut list = div()
            .id("command-list")
            .flex()
            .flex_col()
            .gap_1()
            .size_full()
            .pr_2()
            .overflow_y_scroll()
            .track_scroll(&self.list);
        let mut title = "";
        for i in ids {
            let (group, item) = &self.topics[i];
            if title != group.as_str() {
                title = group;
                list = list.child(
                    div()
                        .text_size(px(12.))
                        .mt_2()
                        .text_color(p.dim)
                        .flex_none()
                        .child(group.clone()),
                );
            }
            let name = text(item, "name");
            let active = selected == Some(i);
            list = list.child(
                div()
                    .id(("topic", i))
                    .flex_none()
                    .text_size(px(13.))
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .when(active, |d| d.bg(p.soft).text_color(p.active))
                    .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                    .child(if name == "errors" {
                        "--help errors".to_owned()
                    } else {
                        format!("--{name}")
                    })
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.selected = Some(i);
                        s.copied = None;
                        s.detail.set_offset(Default::default());
                        cx.notify();
                    })),
            );
        }
        let mut group = div().flex().min_h_0().flex_1().gap_3();
        if let Some(i) = selected {
            let detail = self.reference(&self.topics[i].1, p, cx);
            group = group
                .child(
                    div()
                        .relative()
                        .w(px(188.))
                        .flex_shrink_0()
                        .child(list)
                        .child(Scrollbar::vertical(&self.list).viewport_from_layout()),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .bg(p.panel)
                        .border_1()
                        .border_color(p.edge)
                        .rounded_lg()
                        .child(
                            div()
                                .id("command-body")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.detail)
                                .child(detail),
                        )
                        .child(Scrollbar::vertical(&self.detail).viewport_from_layout()),
                );
        } else {
            group = group
                .items_center()
                .justify_center()
                .text_color(p.dim)
                .child(t("没有匹配的命令。", "No matching commands."));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.query).cleanable(true)),
                    )
                    .child(action("help-alias", "fileskiff --help", p, false).on_click(
                        cx.listener(|_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                "fileskiff --help".into(),
                            ))
                        }),
                    )),
            )
            .child(group)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn native_search_uses_cli_names_and_examples() {
        let items = topics();
        assert!(items.iter().any(
            |(group, item)| text(item, "name") == "select" && matches(group, item, "--SELECT")
        ));
        assert!(items.iter().any(|(_, item)| text(item, "name") == "errors"
            && !item["errors"].as_array().unwrap().is_empty()));
        assert!(
            items
                .iter()
                .all(|(_, item)| values(item, "examples").iter().all(|s| !s.is_empty()))
        );
    }
}
