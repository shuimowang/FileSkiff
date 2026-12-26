//! One in-place locator for paged documents and worksheet cells.
use super::*;
use gpui_component::input::{Input, InputEvent, InputState};

#[derive(Default)]
pub(super) struct Jump {
    pub(super) input: Option<Entity<InputState>>,
    restore: Option<FocusHandle>,
    pub(super) invalid: bool,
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
        if self.full.is_none()
            || (self.page.grid.is_none() && (self.page.pdf_stamp.is_none() || self.page.total < 2))
        {
            return;
        }
        if self.jump.input.is_none() {
            self.close_find(w, cx);
            self.jump.restore = w.focused(cx);
            let value = if self.page.grid.is_some() {
                self.grid.label().unwrap_or_else(|| "A1".into())
            } else {
                (self.pdf.pending.unwrap_or(self.page.current) + 1).to_string()
            };
            let field = cx.new(|cx| InputState::new(w, cx).default_value(value));
            cx.subscribe_in(&field, w, |s, field, ev: &InputEvent, w, cx| {
                if s.jump.input.as_ref() != Some(field) {
                    return;
                }
                match ev {
                    InputEvent::PressEnter { .. } => {
                        let text = field.read(cx).value();
                        if s.page.grid.is_some() {
                            if s.seek_address(text.as_ref(), cx) {
                                s.end_jump(w, cx);
                                return;
                            }
                        } else if let Some(page) = page_index(text.as_ref(), s.page.total) {
                            s.end_jump(w, cx);
                            s.pdf_page(page, cx);
                            return;
                        }
                        s.jump.invalid = true;
                        field.update(cx, |i, cx| i.select_all(w, cx));
                        cx.notify();
                    }
                    InputEvent::Change => {
                        s.jump.invalid = false;
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        s.jump.input = None;
                        s.jump.restore = None;
                        s.jump.invalid = false;
                        cx.notify();
                    }
                    _ => (),
                }
            })
            .detach();
            self.jump.input = Some(field);
        }
        if let Some(field) = &self.jump.input {
            field.update(cx, |i, cx| {
                i.focus(w, cx);
                i.select_all(w, cx)
            });
        }
        cx.notify();
    }
    pub(super) fn end_jump(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.jump.input = None;
        self.jump.invalid = false;
        if let Some(restore) = self.jump.restore.take() {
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
        if let Some(input) = &self.jump.input {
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

#[cfg(test)]
mod tests {
    #[test]
    fn page_input_is_one_based_and_bounded() {
        assert_eq!(super::page_index(" 1 ", 5), Some(0));
        assert_eq!(super::page_index("5", 5), Some(4));
        for s in ["", "0", "-1", "1.1", "6", "9999999999999999999999999"] {
            assert_eq!(super::page_index(s, 5), None)
        }
    }
}
