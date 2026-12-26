//! Local PDF interaction. Use the existing disposable preview worker and
//! pin all operations to the exact document revision used for the image.
use super::*;
use gpui_component::input::{Input, InputEvent, InputState};
use std::sync::atomic::AtomicBool;

#[derive(Default)]
struct Job(Option<Arc<AtomicBool>>);
impl Job {
    fn cancel(&mut self) {
        if let Some(flag) = self.0.take() {
            flag.store(true, Ordering::Release)
        }
    }
    fn start(&mut self) -> Arc<AtomicBool> {
        self.cancel();
        let flag = Arc::new(AtomicBool::new(false));
        self.0 = Some(flag.clone());
        flag
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Default)]
pub(super) struct Document {
    render: Job,
    find: Job,
    copy: Job,
    pub(super) pending: Option<usize>,
    pub(super) jump: Option<Entity<InputState>>,
    restore: Option<FocusHandle>,
    pub(super) jump_invalid: bool,
    note: Option<String>,
    hits: Vec<Hit>,
    limited: bool,
}

struct Hit {
    page: usize,
    count: u64,
    text: String,
    highlight: std::ops::Range<usize>,
}

fn page_index(value: &str, total: usize) -> Option<usize> {
    let page = value.trim().parse::<usize>().ok()?;
    if page == 0 || page > total {
        return None;
    }
    Some(page - 1)
}
impl Inspector {
    pub(super) fn start_jump(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page.pdf_stamp.is_none() || self.full.is_none() || self.page.total < 2 {
            return;
        }
        if self.pdf.jump.is_none() {
            self.close_find(w, cx);
            self.pdf.restore = w.focused(cx);
            let n = self.pdf.pending.unwrap_or(self.page.current) + 1;
            let field = cx.new(|cx| InputState::new(w, cx).default_value(n.to_string()));
            cx.subscribe_in(&field, w, |s, field, ev: &InputEvent, w, cx| {
                if s.pdf.jump.as_ref() != Some(field) {
                    return;
                }
                match ev {
                    InputEvent::PressEnter { .. } => {
                        if let Some(page) =
                            page_index(field.read(cx).value().as_ref(), s.page.total)
                        {
                            s.end_jump(w, cx);
                            s.pdf_page(page, cx);
                        } else {
                            s.pdf.jump_invalid = true;
                            field.update(cx, |i, cx| i.select_all(w, cx));
                            cx.notify();
                        }
                    }
                    InputEvent::Change => {
                        s.pdf.jump_invalid = false;
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        s.pdf.jump = None;
                        s.pdf.restore = None;
                        s.pdf.jump_invalid = false;
                        cx.notify();
                    }
                    _ => (),
                }
            })
            .detach();
            self.pdf.jump = Some(field);
        }
        if let Some(field) = &self.pdf.jump {
            field.update(cx, |i, cx| {
                i.focus(w, cx);
                i.select_all(w, cx)
            });
        }
        cx.notify();
    }
    pub(super) fn end_jump(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.pdf.jump = None;
        self.pdf.jump_invalid = false;
        if let Some(restore) = self.pdf.restore.take() {
            restore.focus(w, cx);
        }
        cx.notify();
    }
    pub(super) fn page_number(
        &self,
        index: usize,
        total: usize,
        p: Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let plain = div()
            .flex_none()
            .when(self.pdf.pending.is_some(), |d| d.text_color(p.active));
        if self.full.is_none() || self.page.pdf_stamp.is_none() {
            return plain
                .child(format!("{} / {}", index + 1, total))
                .into_any_element();
        }
        if let Some(input) = &self.pdf.jump {
            return plain
                .flex()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .w(px(60.))
                        .child(crate::native_picker::view::field(Input::new(input), p)),
                )
                .child(format!("/ {total}"))
                .into_any_element();
        }
        let name = t("跳转到页", "Go to page");
        plain
            .id("pdf-goto")
            .role(Role::Button)
            .aria_label(name)
            .rounded_md()
            .px_2()
            .py_1()
            .cursor_pointer()
            .hover(move |d| d.bg(p.over).text_color(p.active))
            .child(format!("{} / {}", index + 1, total))
            .tooltip(crate::native_picker::view::hint_in(
                crate::native_picker::keys::Scope::Preview,
                t(
                    "输入页码后按回车跳转",
                    "Enter a page number and press Enter",
                ),
                "Ctrl+G",
            ))
            .on_click(cx.listener(|s, _, w, cx| s.start_jump(w, cx)))
            .into_any_element()
    }
}
fn byte_at(s: &str, units: usize) -> Option<usize> {
    let mut n = 0;
    for (i, c) in s.char_indices() {
        if n == units {
            return Some(i);
        }
        n += c.len_utf16();
    }
    (n == units).then_some(s.len())
}
impl Hit {
    fn read(v: &Value, pages: usize) -> Option<Self> {
        let number = |k: &str| usize::try_from(v[k].as_u64()?).ok();
        let page = number("page")?;
        let count = v["count"].as_u64()?;
        let text = v["snippet"].as_str()?;
        if page >= pages || count == 0 || text.len() > 512 {
            return None;
        }
        let start = byte_at(text, number("matchStart")?)?;
        let end = byte_at(text, number("matchEnd")?)?;
        (end > start).then(|| Self {
            page,
            count,
            text: text.to_owned(),
            highlight: start..end,
        })
    }
}

impl Inspector {
    pub(super) fn pdf_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let Some(stamp) = self.page.pdf_stamp.clone() else {
            return;
        };
        let Some(row) = self.row.clone() else { return };
        if page >= self.page.total || self.member.is_some() {
            return;
        }
        self.pdf.render.cancel();
        self.pdf.copy.cancel();
        self.copying = false;
        self.copy_error = None;
        self.copied = false;
        if page == self.page.current {
            self.pdf.pending = None;
            cx.notify();
            return;
        }
        self.pdf.pending = Some(page);
        let cancel = self.pdf.render.start();
        let expanded = self.full.is_some();
        let renderer = cx.svg_renderer();
        let total = self.page.total;
        cx.notify();
        cx.spawn(async move |this, cx| {
            // Combine key repeats and keep the last complete page on screen.
            cx.background_executor()
                .timer(Duration::from_millis(42))
                .await;
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let stop = cancel.clone();
            let result = cx
                .background_spawn(async move {
                    let next =
                        Page::read(&row, page, Some(stamp.clone()), renderer, expanded, &|| {
                            stop.load(Ordering::Acquire)
                        })?;
                    if next.current != page
                        || next.total != total
                        || next.pdf_stamp.as_ref() != Some(&stamp)
                        || next.image.is_none()
                    {
                        return Err(previews::worker::failed());
                    }
                    Ok(next)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                s.pdf.pending = None;
                match result {
                    Err(err) if expanded => s.copy_error = Some(err),
                    Err(err) => s.error = Some(err),
                    Ok(next) => {
                        if let Some(old) = s.page.image.take() {
                            cx.drop_image(old, None);
                        }
                        s.page = next;
                        s.error = None;
                        s.reset_pdf_frame(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn copy_pdf_page(&mut self, cx: &mut Context<Self>) {
        let (Some(row), Some(stamp)) = (&self.row, &self.page.pdf_stamp) else {
            return;
        };
        if self.member.is_some() || self.copying || self.pdf.pending.is_some() {
            return;
        }
        let page = self.page.current;
        let args = json!({"path":row.path,"stamp":stamp,"page":page});
        let sequence = crate::files::clipboard_sequence();
        let cancel = self.pdf.copy.start();
        self.copying = true;
        self.copy_error = None;
        self.copied = false;
        cx.notify();
        let stop = cancel.clone();
        let task = cx.background_spawn(async move {
            let out =
                previews::worker::request("pdf_text", &args, &|| stop.load(Ordering::Acquire))?;
            let text = verified_page_text(&out, page)?;
            crate::files::copy_text_if(text, || {
                !stop.load(Ordering::Acquire)
                    && sequence != 0
                    && sequence == crate::files::clipboard_sequence()
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                s.copying = false;
                s.copied = result.is_ok();
                s.copy_error = result.err();
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn clear_pdf_search(&mut self) {
        self.pdf.find.cancel();
        self.pdf.hits.clear();
        self.pdf.note = None;
        self.pdf.limited = false;
    }
    pub(super) fn find_pdf(&mut self, needle: String, cx: &mut Context<Self>) {
        self.clear_pdf_search();
        cx.notify();
        let (Some(row), Some(stamp)) = (&self.row, &self.page.pdf_stamp) else {
            return;
        };
        if needle.is_empty() || self.member.is_some() {
            return;
        }
        let args = json!({"path":row.path,"stamp":stamp,"query":needle});
        let pages = self.page.total;
        let cancel = self.pdf.find.start();
        self.pdf.note = Some(t("查找中…", "Searching…").into());
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(240))
                .await;
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let stop = cancel.clone();
            let result = cx
                .background_spawn(async move {
                    let out = previews::worker::request("pdf_find", &args, &|| {
                        stop.load(Ordering::Acquire)
                    })?;
                    if out["kind"] != "pdfMatches" {
                        return Err(previews::worker::failed());
                    }
                    let entries = out["entries"]
                        .as_array()
                        .filter(|a| a.len() <= 500)
                        .ok_or_else(previews::worker::failed)?;
                    let hits = entries
                        .iter()
                        .map(|v| Hit::read(v, pages))
                        .collect::<Option<Vec<_>>>()
                        .ok_or_else(previews::worker::failed)?;
                    Ok((hits, out["limited"] == true, out["hasText"] == true))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                match result {
                    Err(err) => s.pdf.note = Some(err),
                    Ok((hits, limited, has_text)) => {
                        s.pdf.limited = limited;
                        s.pdf.note = if !has_text {
                            Some(
                                t(
                                    "没有可搜索的文字。扫描件可能需要先识别文字。",
                                    "No searchable text. Scanned pages may need OCR.",
                                )
                                .into(),
                            )
                        } else if hits.is_empty() {
                            Some(t("未找到匹配文字", "No matching text").into())
                        } else {
                            None
                        };
                        let positions = hits.iter().map(|v| v.page).collect();
                        s.pdf.hits = hits;
                        s.set_pdf_matches(positions, cx);
                    }
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn pdf_context(&self, index: usize, p: Palette) -> Option<Div> {
        let row = div()
            .w_full()
            .flex()
            .flex_none()
            .items_center()
            .px_3()
            .py_1()
            .gap_2()
            .bg(p.group)
            .text_color(p.dim)
            .text_size(px(12.));
        if let Some(note) = &self.pdf.note {
            return Some(row.child(note.clone()));
        }
        let hit = self.pdf.hits.get(index)?;
        let n = hit.page + 1;
        let count = hit.count;
        let style = HighlightStyle {
            color: Some(p.active),
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let sample =
            StyledText::new(hit.text.clone()).with_highlights([(hit.highlight.clone(), style)]);
        Some(
            row.child(
                crate::i18n::fmt!("第 {n} 页 · {count} 处","Page {n} · {count} found";n,count),
            )
            .child(div().flex_1().min_w_0().truncate().child(sample))
            .when(self.pdf.limited, |d| {
                d.child(t("仅显示前 500 个匹配页", "(first 500 matching pages)"))
            }),
        )
    }
}

fn verified_page_text(out: &Value, page: usize) -> Result<&str, String> {
    if out["kind"] != "pdfText" || out["page"].as_u64() != Some(page as u64) {
        return Err(previews::worker::failed());
    }
    let text = out["text"].as_str().ok_or_else(previews::worker::failed)?;
    if text.trim().is_empty() {
        return Err(t("本页没有可复制的文字。", "This page has no text to copy.").into());
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::{Hit, Job, byte_at, verified_page_text};
    use serde_json::json;
    use std::sync::atomic::Ordering;
    #[test]
    fn page_input_is_one_based_and_bounded() {
        assert_eq!(super::page_index(" 1 ", 5), Some(0));
        assert_eq!(super::page_index("5", 5), Some(4));
        for s in ["", "0", "-1", "1.1", "6", "9999999999999999999999999"] {
            assert_eq!(super::page_index(s, 5), None)
        }
    }
    #[test]
    fn snippets_count_utf16_units_but_never_split_a_glyph() {
        let mut entry = json!({"page":2,"count":1,"snippet":"a🚀海岛","matchStart":3,"matchEnd":5});
        let hit = Hit::read(&entry, 3).unwrap();
        assert_eq!(&hit.text[hit.highlight], "海岛");
        assert_eq!(byte_at("a🚀海岛", 2), None);
        assert!(Hit::read(&entry, 2).is_none());
        entry["matchStart"] = 2.into();
        assert!(Hit::read(&entry, 3).is_none());
    }
    #[test]
    fn wrong_or_blank_page_does_not_write_to_the_clipboard() {
        let mut v = json!({"kind":"pdfText","page":1,"text":"  body\r\n"});
        assert_eq!(verified_page_text(&v, 1).unwrap(), "  body\r\n");
        assert!(verified_page_text(&v, 2).is_err());
        v["text"] = " \n\r".into();
        assert!(verified_page_text(&v, 1).is_err());
    }
    #[test]
    fn pending_pdf_tasks_end_on_replacement_or_close() {
        let mut job = Job::default();
        let first = job.start();
        let latest = job.start();
        assert!(first.load(Ordering::Acquire));
        assert!(!latest.load(Ordering::Acquire));
        drop(job);
        assert!(latest.load(Ordering::Acquire));
    }
}
