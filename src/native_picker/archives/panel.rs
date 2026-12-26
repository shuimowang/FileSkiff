use super::*;
use gpui_component::{scroll::Scrollbar, tooltip::Tooltip};

fn tool(
    id: &'static str,
    sym: &'static str,
    tip: &'static str,
    key: &'static str,
    p: Palette,
) -> Stateful<Div> {
    let scope = if matches!(id, "prev-member" | "next-member") {
        keys::Scope::Preview
    } else {
        keys::Scope::Main
    };
    icon_button(id, sym, p).tooltip(crate::native_picker::view::hint_in(scope, tip, key))
}
fn dim(s: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_size(px(META))
        .line_height(px(18.))
        .text_color(p.dim)
        .child(s.into())
}

// Only request known, file-independent Shell associations. An archive
// member name is never used as a real path, even for icons and links.
// The ordinary native icon cache batches these jobs for visible rows only.
fn association(name: &str) -> Option<String> {
    let suffix = name.rsplit_once('.')?.1;
    if suffix.len() > 8 {
        return None;
    }
    let ext = suffix.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "log"
            | "pdf"
            | "csv"
            | "rtf"
            | "doc"
            | "docx"
            | "docm"
            | "xls"
            | "xlsx"
            | "xlsm"
            | "ppt"
            | "pptx"
            | "pptm"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "avif"
            | "svg"
            | "mp3"
            | "wav"
            | "flac"
            | "m4a"
            | "mp4"
            | "avi"
            | "mkv"
            | "mov"
            | "webm"
            | "json"
            | "xml"
            | "toml"
            | "yaml"
            | "sql"
            | "html"
            | "css"
            | "rs"
            | "java"
            | "cpp"
            | "h"
            | "c"
            | "ts"
            | "zip"
            | "7z"
            | "rar"
            | "tar"
            | "gz"
            | "xz"
    )
    .then(|| format!("item.{ext}"))
}

fn fallback_icon(name: &str, folder: bool, p: Palette) -> AnyElement {
    let mut frame = div()
        .size(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    if folder {
        frame = frame.child(
            div()
                .w(px(17.))
                .h(px(13.))
                .relative()
                .child(
                    div()
                        .absolute()
                        .w(px(8.))
                        .h(px(4.))
                        .rounded_sm()
                        .bg(rgb(0xefaa35)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .w_full()
                        .h(px(11.))
                        .rounded_sm()
                        .bg(rgb(0xffc142)),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .w_full()
                        .h(px(2.))
                        .bg(rgb(0xffdb72)),
                ),
        );
    } else {
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        let (code, color) = if ext.eq_ignore_ascii_case("exe") {
            ("\u{e8a5}", p.active)
        } else if ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url") {
            ("\u{e71b}", p.dim)
        } else {
            ("\u{e7c3}", p.dim)
        };
        frame = frame.child(glyph(code).text_color(color));
    }
    frame.into_any_element()
}

impl Browser {
    fn crumbs(&self, d: &Draft, p: Palette, cx: &Context<Self>) -> Div {
        let list = &d.listing;
        let mut line = div()
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(p.divider)
            .bg(p.bg)
            .flex_none()
            .child(
                tool("member-up", "\u{e74a}", t("上一级", "Up"), "Alt+↑", p)
                    .when(list.path.is_empty(), |d| d.opacity(0.35))
                    .on_click(cx.listener(|s, _, w, cx| s.member_up(w, cx))),
            )
            .child(
                div()
                    .id("member-root")
                    .cursor_pointer()
                    .rounded_md()
                    .px_2()
                    .py_1()
                    .hover(move |d| d.bg(p.over))
                    .child(t("根目录", "Root"))
                    .on_click(cx.listener(|s, _, w, cx| s.member_go(String::new(), w, cx))),
            );
        let parts = list
            .path
            .split('/')
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>();
        let mut path = String::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                path.push('/');
            }
            path.push_str(part);
            if parts.len() - i > 3 {
                if i == 0 {
                    line = line.child(dim("…", p));
                }
                continue;
            }
            let target = path.clone();
            let tip = path.clone();
            line = line
                .child(glyph("\u{e76c}").text_size(px(10.)).text_color(p.dim))
                .child(
                    div()
                        .id(("crumb", i))
                        .min_w_0()
                        .truncate()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.over))
                        .child(part.to_string())
                        .when(i + 1 == parts.len(), |d| {
                            d.text_color(p.active).font_weight(FontWeight::SEMIBOLD)
                        })
                        .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                        .on_click(
                            cx.listener(move |s, _, w, cx| s.member_go(target.clone(), w, cx)),
                        ),
                );
        }
        line.child(div().flex_1()).child(
            div()
                .w(relative(0.34))
                .min_w(px(122.))
                .child(field(Input::new(&self.archives.filter), p)),
        )
    }
    fn member_list(&self, d: &Draft, p: Palette, cx: &Context<Self>) -> Div {
        let list = &d.listing;
        let count = list.shown.len();
        let n = d.selected.len();
        let heading = div()
            .flex()
            .items_center()
            .flex_none()
            .gap_3()
            .px_4()
            .h(px(36.))
            .bg(p.chrome)
            .text_size(px(META))
            .line_height(px(18.))
            .border_b_1()
            .border_color(p.divider)
            .child(
                div()
                    .id("all-members")
                    .cursor_pointer()
                    .text_color(p.active)
                    .child(t("全选", "Select all"))
                    .on_click(cx.listener(|s, _, w, cx| s.member_all(w, cx))),
            )
            .child(dim(
                crate::i18n::fmt!("{count} 项","{count} items";count),
                p,
            ))
            .when(n > 0, |d| {
                d.child(
                    div()
                        .text_color(p.active)
                        .child(crate::i18n::fmt!("已选择 {n} 项","Selected {n}";n)),
                )
                .child(
                    div()
                        .id("clear-members")
                        .cursor_pointer()
                        .text_color(p.active)
                        .child(t("清除选择", "Clear selection"))
                        .on_click(cx.listener(|s, _, w, cx| {
                            if let Some(d) = &mut s.archives.draft {
                                d.selected.clear();
                            }
                            s.focus.focus(w, cx);
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1())
            .child(dim(t("大小", "Size"), p));
        let frame = div().flex().flex_col().flex_1().min_h_0().child(heading);
        if count == 0 {
            let note = if list.searching {
                t("搜索中…", "Searching…")
            } else if !list.term.is_empty() {
                t("没有符合条件的项目", "No matching items")
            } else if list.path.is_empty() {
                t("压缩包为空。", "This archive is empty.")
            } else {
                t("空文件夹", "Empty folder")
            };
            return frame.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_color(p.dim)
                    .child(note),
            );
        }
        let longer = !list.term.is_empty();
        let rows = uniform_list(
            "members-list",
            count,
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let Some(d) = &s.archives.draft else {
                    return vec![];
                };
                range
                    .filter_map(|i| {
                        let item = d.entries.get(*d.listing.shown.get(i)?)?;
                        let picked = d.selected.contains(&item.id);
                        let current = d.listing.cursor == Some(i);
                        let (parent, name) = item.path.rsplit_once('/').unwrap_or(("", &item.path));
                        let tip = item.path.clone();
                        let checkbox = div()
                            .id("member-check")
                            .h_full()
                            .w(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(check(picked, p))
                            .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                cx.stop_propagation();
                                if e.click_count() == 1 {
                                    s.member_choose(i, true, e.modifiers().shift, w, cx);
                                }
                            }));
                        let icon = if !item.folder
                            && let Some(placeholder) = association(name)
                        {
                            s.icons.icon(&placeholder, false, cx)
                        } else {
                            fallback_icon(name, item.folder, p)
                        };
                        Some(
                            div()
                                .id(("entry", item.id as usize))
                                .flex()
                                .items_center()
                                .h(px(if longer { 52. } else { 36. }))
                                .w_full()
                                .pl_2()
                                .pr_4()
                                .gap_2()
                                .cursor_pointer()
                                .border_1()
                                .border_color(if current {
                                    p.active
                                } else {
                                    transparent_black()
                                })
                                .when(picked, |d| d.bg(p.selected))
                                .when(current && !picked, |d| d.bg(p.over))
                                .hover(move |d| d.bg(if picked { p.selected } else { p.over }))
                                .child(checkbox)
                                .child(icon)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().child(name.to_owned()))
                                        .when(longer, |d| {
                                            d.child(
                                                dim(
                                                    if parent.is_empty() { "/" } else { parent }
                                                        .to_owned(),
                                                    p,
                                                )
                                                .truncate(),
                                            )
                                        }),
                                )
                                .when(item.encrypted, |d| {
                                    d.child(glyph("\u{e72e}").text_color(p.dim))
                                })
                                .child(dim(
                                    if item.folder {
                                        t("文件夹", "Folder").to_owned()
                                    } else {
                                        bytes(item.bytes)
                                    },
                                    p,
                                ))
                                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                                .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                                    cx.stop_propagation();
                                    if e.click_count() >= 2 {
                                        s.open_member(i, w, cx)
                                    } else {
                                        s.member_choose(
                                            i,
                                            e.modifiers().control,
                                            e.modifiers().shift,
                                            w,
                                            cx,
                                        )
                                    }
                                })),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&list.scroll);
        frame.child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(rows)
                .child(Scrollbar::vertical(&list.scroll).viewport_from_layout()),
        )
    }
    pub(super) fn archive_browser(
        &self,
        d: &Draft,
        p: Palette,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let file = Path::new(&d.paths[0])
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&d.paths[0])
            .to_owned();
        let list = &d.listing;
        let inner = list.preview.is_some();
        let current = list.at(&d.entries);
        let enabled = self.archives.job.is_none();
        let mut header = div()
            .h(px(53.))
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .border_b_1()
            .border_color(p.divider)
            .bg(p.chrome)
            .flex_none()
            .child(glyph("\u{e7b8}").text_color(p.active));
        if inner {
            header = header
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .child(current.map_or(file, |e| e.path.clone())),
                )
                .child(
                    tool(
                        "prev-member",
                        "\u{e76b}",
                        t("上一项", "Previous item"),
                        "←",
                        p,
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.preview_step(false, w, cx))),
                )
                .child(
                    tool("next-member", "\u{e76c}", t("下一项", "Next item"), "→", p)
                        .on_click(cx.listener(|s, _, w, cx| s.preview_step(true, w, cx))),
                )
                .child(
                    action("member-return", t("返回列表", "Back to list"), p, false)
                        .tooltip(crate::native_picker::view::hint(
                            t("返回列表", "Back to list"),
                            "Esc",
                        ))
                        .on_click(cx.listener(|s, _, w, cx| s.dismiss_member(w, cx))),
                );
        } else {
            header = header
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(16.))
                        .line_height(px(22.))
                        .child(file),
                )
                .when(enabled, |header| {
                    header.child(
                        action(
                            "open-externally",
                            if d.choose_app {
                                t("选择其他应用", "Choose another app")
                            } else {
                                t("用默认应用打开", "Open in default app")
                            },
                            p,
                            false,
                        )
                        .on_click(cx.listener(|s, _, w, cx| s.archive_default(w, cx))),
                    )
                })
                .child(
                    tool(
                        "close-archive",
                        "\u{e711}",
                        if enabled {
                            t("关闭", "Close")
                        } else {
                            t("取消", "Cancel")
                        },
                        if enabled && !list.term.is_empty() {
                            ""
                        } else {
                            "Esc"
                        },
                        p,
                    )
                    .on_click(cx.listener(|s, _, w, cx| s.archive_close(w, cx))),
                );
        }
        let mut panel = div()
            .flex()
            .flex_col()
            .w(relative(0.93))
            .max_w(px(if inner { 1240. } else { 960. }))
            .h(relative(if inner { 0.93 } else { 0.88 }))
            .max_h(px(if inner { 1600. } else { 802. }))
            .rounded_xl()
            .border_1()
            .border_color(p.edge)
            .overflow_hidden()
            .shadow_lg()
            .occlude()
            .text_color(p.ink)
            .text_size(px(BODY))
            .line_height(px(LINE))
            .bg(p.bg)
            .child(header);
        if let Some(preview) = &list.preview {
            panel = panel.child(div().min_h_0().flex_1().child(preview.clone()));
        } else if let Some(job) = &self.archives.job {
            let text = if job.stopping {
                t("正在取消…", "Cancelling…")
            } else {
                job.kind.label()
            };
            panel = panel.child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .child(dim(text, p))
                    .child(
                        action("cancel-read", t("取消", "Cancel"), p, false)
                            .tooltip(crate::native_picker::view::hint(t("取消", "Cancel"), "Esc"))
                            .on_click(cx.listener(|s, _, w, cx| s.archive_close(w, cx))),
                    ),
            );
        } else {
            if d.stamp.is_some() {
                panel = panel
                    .child(self.crumbs(d, p, cx))
                    .child(self.member_list(d, p, cx));
            } else {
                panel = panel.child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .items_center()
                        .justify_center()
                        .text_color(p.dim)
                        .child(
                            glyph(if d.locked { "\u{e72e}" } else { "\u{ea39}" })
                                .text_size(px(32.)),
                        ),
                );
            }
            let mut bottom = div()
                .flex_none()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_2()
                .bg(p.chrome)
                .border_t_1()
                .border_color(p.divider);
            if !d.message.is_empty() {
                bottom = bottom.child(
                    div()
                        .text_color(p.danger)
                        .text_size(px(META))
                        .line_height(px(18.))
                        .line_clamp(2)
                        .child(d.message.clone()),
                );
            }
            if d.locked {
                bottom = bottom.child(self.password_form(d, p, cx));
            }
            if d.stamp.is_some() && !d.entries.is_empty() {
                bottom = bottom.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(dim(t("保存目录", "Save to"), p))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(field(Input::new(&self.archives.folder), p)),
                        ),
                );
            }
            let narrow = f32::from(w.viewport_size().width) < 820.;
            let mut footer = div().flex().flex_wrap().items_center().gap_2();
            if d.stamp.is_some() && !narrow {
                footer=footer.child(dim(t("双击打开目录或预览文件 · 空格预览 · 重名自动编号","Double-click to browse or preview · Space to preview · Conflicts are numbered").replace(t("空格预览", "Space to preview"), &keys::preview_label(cx)),p).truncate().min_w_0().flex_1());
            } else {
                footer = footer.child(div().flex_1());
            }
            if let Some(pos) = list.cursor
                && current.is_some_and(|e| !e.folder)
            {
                footer = footer.child(
                    action("preview-member", t("预览", "Preview"), p, false)
                        .tooltip(crate::native_picker::view::hint(
                            t("预览", "Preview"),
                            "Space",
                        ))
                        .on_click(cx.listener(move |s, _, w, cx| s.open_member(pos, w, cx))),
                );
            }
            if d.stamp.is_none() || !d.entries.is_empty() {
                let text = if d.stamp.is_none() {
                    if d.locked {
                        t("解锁", "Unlock")
                    } else {
                        t("重试", "Retry")
                    }
                } else if d.layout != Extraction::Default {
                    match d.layout {
                        Extraction::ExtractHere => t("解压到此处", "Extract here"),
                        Extraction::ExtractTo => {
                            t("解压到同名文件夹", "Extract to matching folder")
                        }
                        Extraction::SmartExtract => t("智能解压", "Smart extract"),
                        Extraction::Default => unreachable!(),
                    }
                } else if d.selected.is_empty() {
                    t("全部解压", "Extract all")
                } else {
                    t("解压所选", "Extract selected")
                };
                footer = footer.child(
                    action("submit-members", text, p, true)
                        .on_click(cx.listener(|s, _, w, cx| s.archive_apply(w, cx))),
                );
            }
            panel = panel.child(bottom.child(footer));
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x02070f88))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::association;
    #[test]
    fn virtual_names_cannot_become_executable_or_path_icon_requests() {
        assert_eq!(
            association("folder/demo.XLSX").as_deref(),
            Some("item.xlsx")
        );
        assert_eq!(
            association(r"server\share\test.png").as_deref(),
            Some("item.png")
        );
        for s in [
            "a.exe",
            "a.pdf.Exe",
            "a.LNK",
            "icon.ico",
            "a.url",
            "a.pdf:secret",
            "a.cmd",
            "a.zip.js",
        ] {
            assert_eq!(association(s), None);
        }
    }
}
