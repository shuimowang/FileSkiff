// Constructed by GPUI only after its dwell threshold. No Shell lookup or
// directory scan happens on pointer movement or the UI thread.
struct HoverCard {
    palette: Palette,
    name: String,
    path: String,
    details: Vec<(String, String)>,
}
impl HoverCard {
    fn builder(
        row: &Row,
        p: Palette,
        session: &Session,
        folder: Option<folder_sizes::Reading>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static + use<> {
        let row = row.clone();
        let hidden = session.show_hidden;
        let protected = session.options.protected && hidden;
        move |_, cx| {
            let row = row.clone();
            cx.new(|cx| {
                let mut details = Vec::new();
                if !row.dir {
                    details.push((t("大小", "Size").into(), bytes(row.bytes)));
                } else if let Some(value) = folder {
                    details.push((t("大小", "Size").into(), value.label()));
                    details.push((t("统计", "Measurement").into(), value.note(cx)));
                }
                if !row.modified.is_empty() {
                    details.push((t("修改时间", "Modified").into(), row.modified.text()));
                }
                let path = row.path.clone();
                if Path::new(&path).is_absolute() && !path.starts_with(r"\\") {
                    let work = cx.background_executor().spawn(async move {
                        let meta =
                            crate::preview_meta::details(&json!({"path":path})).unwrap_or_default();
                        let summary = if row.dir {
                            crate::infotip::summary(&path, hidden, protected)
                        } else {
                            Value::Null
                        };
                        (meta, summary)
                    });
                    cx.spawn(async move |this, cx| {
                        let (meta, summary) = work.await;
                        let _ = this.update(cx, |tip: &mut Self, cx| {
                            if let Some(kind) = meta["typeName"].as_str().filter(|v| !v.is_empty())
                            {
                                tip.details
                                    .insert(0, (t("类型", "Type").into(), kind.into()));
                            }
                            if let Some(ms) = meta["created"].as_i64() {
                                tip.details.push((
                                    t("创建时间", "Created").into(),
                                    data::modified(Some(ms)),
                                ));
                            }
                            if let Some(names) = summary["names"].as_array() {
                                let count = summary["files"].as_u64().unwrap_or_default()
                                    + summary["folders"].as_u64().unwrap_or_default();
                                let more = if summary["partial"] == true { "+" } else { "" };
                                let names = names
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .take(4)
                                    .collect::<Vec<_>>()
                                    .join("  ·  ");
                                tip.details.push((format!("{count}{more}"), names));
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                }
                Self {
                    palette: p,
                    name: row.name,
                    path: row.path,
                    details,
                }
            })
            .into()
        }
    }
}
impl Render for HoverCard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .w(px(315.))
            .rounded_lg()
            .shadow_lg()
            .border_1()
            .border_color(p.edge)
            .bg(p.group)
            .text_color(p.ink)
            .p_3()
            .flex()
            .flex_col()
            .gap_1()
            .text_size(px(12.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(13.))
                    .truncate()
                    .child(self.name.clone()),
            )
            .children(self.details.iter().map(|(label, detail)| {
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(80.))
                            .text_color(p.dim)
                            .truncate()
                            .child(label.clone()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(detail.clone()))
            }))
            .child(
                div()
                    .text_color(p.dim)
                    .pt_1()
                    .border_t_1()
                    .border_color(p.edge)
                    .child(self.path.clone()),
            )
    }
}
