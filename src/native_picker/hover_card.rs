// Both desktop renderers use the listing snapshot; never stat a normal
// file just because the pointer moved across it.
pub(crate) fn item_tip_fields(
    name: &str,
    dir: bool,
    size: Option<u64>,
    modified: Option<i64>,
) -> Vec<(&'static str, String)> {
    let mut rows = vec![(t("类型", "Type"), type_label(name, dir))];
    if !dir && let Some(n) = size {
        rows.push((t("大小", "Size"), bytes(n)))
    }
    if let Some(ms) = modified.filter(|v| *v != 0) {
        let date = data::modified(Some(ms));
        if !date.is_empty() {
            rows.push((t("修改时间", "Modified"), date))
        }
    }
    rows
}

pub(super) fn mapped_item_tip(
    row: Row,
    p: Palette,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| {
        let row = row.clone();
        cx.new(|cx| {
            let details = item_tip_fields(
                &row.name,
                row.dir,
                row.size_known.then_some(row.bytes),
                row.modified.ms(),
            )
            .into_iter()
            .map(|(label, value)| (label.to_owned(), value))
            .collect();
            if !row.dir && crate::files::shortcut::is_link(Path::new(&row.path)) {
                let file = row.path.clone();
                let work = cx
                    .background_executor()
                    .spawn(async move { crate::infotip::shortcut_target(&file) });
                cx.spawn(async move |this, cx| {
                    if let Some(target) = work.await {
                        let _ = this.update(cx, |tip: &mut HoverCard, cx| {
                            tip.details.push((t("目标", "Target").into(), target));
                            cx.notify()
                        });
                    }
                })
                .detach();
            }
            HoverCard {
                palette: p,
                name: row.name,
                path: row.path,
                details,
            }
        })
        .into()
    }
}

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
// GPUI's normal word breaking treats a drive prefix as a whole word,
// sometimes leaving "C:" on a line of its own. Match the desktop canvas
// by measuring display-only lines without changing the actual path.
fn hover_path(text: &str, width: f32, w: &Window) -> Div {
    let lines = crate::infotip::wrap(text, 4, |part| {
        let run = w.text_style().to_run(part.len());
        w.text_system()
            .shape_line(part.to_string().into(), px(12.), &[run], None)
            .width
            <= px(width)
    });
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .children(lines.into_iter().map(|line| div().truncate().child(line)))
}
impl Render for HoverCard {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        const WIDTH: f32 = 342.;
        const LABEL: f32 = 80.;
        const CONTENT: f32 = WIDTH - 28.;
        div()
            .w(px(WIDTH))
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
                    .line_clamp(3)
                    .child(self.name.clone()),
            )
            .children(self.details.iter().map(|(label, detail)| {
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(LABEL))
                            .text_color(p.dim)
                            .truncate()
                            .child(label.clone()),
                    )
                    .child(if detail.contains('\\') {
                        hover_path(detail, CONTENT - LABEL - 8., w).flex_1()
                    } else {
                        div().flex_1().min_w_0().line_clamp(3).child(detail.clone())
                    })
            }))
            .child(
                div()
                    .text_color(p.dim)
                    .pt_1()
                    .border_t_1()
                    .border_color(p.edge)
                    .child(hover_path(&self.path, CONTENT, w)),
            )
    }
}
