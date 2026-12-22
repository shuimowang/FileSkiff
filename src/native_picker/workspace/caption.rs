//! File-browser title bar. Windows receives the actual non-client hit
//! codes for system buttons and drag space. Never bypass WM_CLOSE.
use super::*;

const HEIGHT: f32 = 36.;
const BUTTON: f32 = 44.;

fn button(
    id: &'static str,
    label: &'static str,
    symbol: &'static str,
    area: WindowControlArea,
    close: bool,
    p: Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tooltip(view::hint(label, if close { "Alt+F4" } else { "" }))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(BUTTON))
        .h_full()
        .window_control_area(area)
        .text_color(p.ink)
        .hover(move |s| {
            if close {
                s.bg(rgb(0xc42b1c)).text_color(rgb(0xffffff))
            } else {
                s.bg(p.over)
            }
        })
        .active(move |s| {
            if close {
                s.bg(rgb(0xaa2419)).text_color(rgb(0xffffff))
            } else {
                s.bg(p.edge)
            }
        })
        .child(glyph(symbol).text_size(px(10.)))
}

pub(super) fn drag() -> Div {
    div()
        .h_full()
        .flex_1()
        .min_w_0()
        .window_control_area(WindowControlArea::Drag)
}

pub(super) fn interface_font() -> Font {
    static FONT: OnceLock<Font> = OnceLock::new();
    FONT.get_or_init(|| {
        let mut ui = font("Segoe UI");
        ui.fallbacks = Some(FontFallbacks::from_fonts(vec![
            "Microsoft YaHei UI".into(),
            "Microsoft JhengHei UI".into(),
            "Yu Gothic UI".into(),
            "Malgun Gothic".into(),
            "Segoe UI Emoji".into(),
        ]));
        ui
    })
    .clone()
}

impl Workspace {
    pub(super) fn caption(&self, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let maximized = w.is_maximized();
        let modal = self.viewer.is_some()
            || self.settings.is_some()
            || self.services.is_some()
            || self.task_panel
            || self.locked(cx);
        let controls = div()
            .flex()
            .items_center()
            .h_full()
            .flex_none()
            .child(button(
                "window-minimize",
                t("最小化", "Minimize"),
                "\u{e921}",
                WindowControlArea::Min,
                false,
                p,
            ))
            .child(button(
                "window-zoom",
                if maximized {
                    t("还原", "Restore")
                } else {
                    t("最大化", "Maximize")
                },
                if maximized { "\u{e923}" } else { "\u{e922}" },
                WindowControlArea::Max,
                false,
                p,
            ))
            .child(button(
                "window-close",
                t("关闭", "Close"),
                "\u{e8bb}",
                WindowControlArea::Close,
                true,
                p,
            ));

        div()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .h(px(HEIGHT))
            .bg(p.panel)
            .border_b_1()
            .border_color(p.edge)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(self.strip(p, w, cx))
                    .when(modal, |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .occlude()
                                .bg(p.panel.opacity(0.4))
                                .window_control_area(WindowControlArea::Drag),
                        )
                    }),
            )
            .child(div().flex_none().w(px(1.)).h(px(15.)).bg(p.edge))
            .child(controls)
    }
}
