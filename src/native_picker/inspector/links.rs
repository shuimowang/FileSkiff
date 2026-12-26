//! Shortcut properties are display data, never a command to execute.
use super::*;
use crate::native_picker::view::hint;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Target,
    Working,
    Arguments,
    Description,
}
pub(super) struct LinkProperty {
    field: Field,
    label: String,
    raw: String,
    locate: bool,
}
impl LinkProperty {
    pub(super) fn read(item: &Value) -> Option<Self> {
        let field = match item["kind"].as_str()? {
            "target" => Field::Target,
            "working" => Field::Working,
            "arguments" => Field::Arguments,
            "description" => Field::Description,
            _ => return None,
        };
        let text = item["text"].as_str()?.to_owned();
        if text.is_empty() || text.contains('\0') || text.len() > 131072 {
            return None;
        }
        Some(Self {
            field,
            label: item["label"].as_str()?.to_owned(),
            raw: text,
            locate: matches!(field, Field::Target | Field::Working) && item["canLocate"] == true,
        })
    }
    fn copy_id(&self) -> &'static str {
        match self.field {
            Field::Target => "link-copy-target",
            Field::Working => "link-copy-working",
            Field::Arguments => "link-copy-args",
            Field::Description => "link-copy-description",
        }
    }
    fn content(&self, p: Palette, full: bool) -> Div {
        // Windows paths do not wrap like prose. Keep the destination's
        // name legible and use middle ellipsis for the parent in a narrow
        // pane. The complete unmodified value remains available for copy.
        let body = div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .text_color(p.ink)
            .text_size(px(13.))
            .line_height(px(19.));
        let path_line = |s: &str| {
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_ellipsis_middle()
                .child(s.to_owned())
        };
        if self.locate {
            if !full
                && self.field == Field::Target
                && let Some(at) = self.raw.rfind(['\\', '/'])
                && at + 1 < self.raw.len()
            {
                let (directory, leaf) = self.raw.split_at(at + 1);
                return body
                    .gap_1()
                    .child(path_line(leaf).font_weight(FontWeight::SEMIBOLD))
                    .child(path_line(directory).text_color(p.dim).text_size(px(12.)));
            }
            return body.child(path_line(&self.raw));
        }
        body.child(
            div()
                .w_full()
                .overflow_hidden()
                .line_clamp(if full { 8 } else { 3 })
                .child(limit(&self.raw, 1200)),
        )
    }
}

fn resolve(
    link: &str,
    expected: &str,
    working: bool,
    roots: &[String],
    stop: &dyn Fn() -> bool,
) -> Result<LinkLocation, String> {
    let args = json!({"path":link,"expected":expected,"working":working});
    let reply = previews::worker::request("shortcut_location", &args, stop)?;
    let invalid = || {
        t(
            "无法定位此路径，目标可能已移动、删除或暂时无法访问。",
            "The target may have moved, been deleted, or become inaccessible.",
        )
        .to_owned()
    };
    let folder = reply["folder"]
        .as_str()
        .filter(|p| data::in_scope(p, roots))
        .ok_or_else(invalid)?;
    let target = reply["target"].as_str();
    if let Some(target) = target
        && (working
            || !data::in_scope(target, roots)
            || Path::new(target).parent().is_none_or(|p| {
                crate::files::path_key(p) != crate::files::path_key(Path::new(folder))
            }))
    {
        return Err(invalid());
    }
    Ok(LinkLocation {
        folder: folder.to_owned(),
        target: target.map(str::to_owned),
    })
}

impl Inspector {
    pub(in super::super) fn show_link_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.page.link_error = Some(message);
        cx.notify();
    }
    fn locate_link(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.member.is_some() || self.page.locating.is_some() {
            return;
        }
        let Some(row) = self
            .row
            .as_ref()
            .filter(|r| !r.dir && crate::files::shortcut::is_link(Path::new(&r.path)))
        else {
            return;
        };
        let Some(field) = self.page.link.get(index).filter(|v| v.locate) else {
            return;
        };
        let path = row.path.clone();
        let working = field.field == Field::Working;
        let raw = field.raw.clone();
        let roots = self.roots.clone();
        self.page.locating = Some(index);
        self.page.link_error = None;
        let epoch = self.epoch.clone();
        let ticket = epoch.load(Ordering::Relaxed);
        let task = cx.background_spawn(async move {
            resolve(&path, &raw, working, &roots, &|| {
                epoch.load(Ordering::Relaxed) != ticket
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.epoch.load(Ordering::Relaxed) != ticket {
                    return;
                }
                s.page.locating = None;
                match result {
                    Ok(location) => cx.emit(location),
                    Err(message) => s.page.link_error = Some(message),
                }
                cx.notify()
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn link_view(&self, p: Palette, cx: &Context<Self>) -> Div {
        let mut body = div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .rounded_lg()
            .bg(p.group)
            .px_3()
            .py_1();
        for (index, property) in self.page.link.iter().enumerate() {
            let working = property.field == Field::Working;
            let copy_title = match property.field {
                Field::Target => t("复制目标路径", "Copy target path"),
                Field::Working => t("复制路径", "Copy path"),
                _ => t("复制文本", "Copy text"),
            };
            let copied = self.page.link_copied == Some(index);
            let mut head = div().w_full().flex().items_center().gap_1().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(p.dim)
                    .text_size(px(12.))
                    .child(property.label.clone()),
            );
            if property.locate {
                let title = if working {
                    t("打开起始位置", "Open working directory")
                } else {
                    t("定位目标文件", "Show target in folder")
                };
                let icon = if self.page.locating == Some(index) {
                    "\u{e823}"
                } else if working {
                    "\u{e8b7}"
                } else {
                    "\u{e8da}"
                };
                head = head.child(
                    icon_button(
                        if working {
                            "link-work-dir"
                        } else {
                            "link-reveal"
                        },
                        icon,
                        p,
                    )
                    .role(Role::Button)
                    .aria_label(title)
                    .tooltip(hint(title, ""))
                    .when(self.page.locating.is_some(), |d| d.opacity(0.55))
                    .on_click(cx.listener(move |s, _, _, cx| s.locate_link(index, cx))),
                );
            }
            head = head.child(
                icon_button(
                    property.copy_id(),
                    if copied { "\u{e73e}" } else { "\u{e8c8}" },
                    p,
                )
                .role(Role::Button)
                .aria_label(copy_title)
                .tooltip(hint(copy_title, ""))
                .when(copied, |d| d.text_color(p.active))
                .on_click(cx.listener(move |s, _, _, cx| {
                    if let Some(v) = s.page.link.get(index) {
                        cx.write_to_clipboard(ClipboardItem::new_string(v.raw.clone()));
                        s.page.link_copied = Some(index);
                        cx.notify();
                    }
                })),
            );
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .flex_none()
                    .pb_2()
                    .when(index > 0, |d| d.border_t_1().border_color(p.divider).pt_1())
                    .child(head)
                    .child(
                        div()
                            .id(("link-value", index))
                            .min_w_0()
                            .w_full()
                            .overflow_hidden()
                            .child(property.content(p, self.full.is_some()))
                            .tooltip(hint(limit(&property.raw, 1024), "")),
                    ),
            );
        }
        if let Some(message) = &self.page.link_error {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(p.danger)
                    .py_2()
                    .child(message.clone()),
            );
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, LinkProperty};
    use serde_json::json;
    #[test]
    fn only_paths_can_be_located_even_if_a_property_claims_otherwise() {
        for (kind, expected) in [
            ("target", true),
            ("working", true),
            ("arguments", false),
            ("description", false),
        ] {
            let value = "非常长的名字".repeat(240);
            let field = LinkProperty::read(
                &json!({"kind":kind,"label":"Test","text":value,"canLocate":true}),
            )
            .unwrap();
            assert_eq!(field.raw, value);
            assert_eq!(field.locate, expected);
        }
        let no_locate =
            LinkProperty::read(&json!({"kind":"target","label":"Test","text":"shell:AppsFolder"}))
                .unwrap();
        assert_eq!(no_locate.field, Field::Target);
        assert!(!no_locate.locate);
    }
}
