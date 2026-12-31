//! A passive overlay in a browsing window. Never open another HWND or
//! contact a server for release notes. The About page reuses this content.
use super::{
    view::{Palette, action, glyph, hint, icon_button},
    workspace::Workspace,
    *,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Notice {
    Hidden,
    Brief,
    Details,
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn available() -> bool {
    // A later build without notes should never describe an earlier release.
    VERSION == "2.0.0-preview.161"
}

pub(super) fn label() -> &'static str {
    t("看改了什么", "What’s new")
}

pub(super) fn details(p: Palette) -> Div {
    let items = [
        (
            "\u{e916}",
            t(
                "倒计时有七档常用时长，点击即可开始。也可以用铅笔按钮自定义时间。",
                "Pick one of seven durations or use the pencil to set a custom time.",
            ),
        ),
        (
            "\u{ea8f}",
            t(
                "时间到时，组件会保留完成提示。可在「更多」中单独关闭到时提醒。",
                "The timer stays marked as finished. Turn off notifications for each timer under More.",
            ),
        ),
        (
            "\u{e72c}",
            t(
                "点击「再来一次」可重复上次的时长。独立的时钟组件已移除。",
                "Select Start again to repeat the last duration. The clock widget has been removed.",
            ),
        ),
    ];
    div()
        .flex()
        .flex_col()
        .gap_2()
        .text_color(p.dim)
        .text_size(px(13.))
        .line_height(px(20.))
        .children(items.into_iter().map(|(icon, text)| {
            div()
                .flex()
                .gap_2()
                .items_start()
                .child(
                    glyph(icon)
                        .text_color(p.active)
                        .flex_none()
                        .text_size(px(14.)),
                )
                .child(div().flex_1().min_w_0().child(text))
        }))
}

impl Workspace {
    pub(super) fn check_upgrade(&self, session: &Session, cx: &mut Context<Self>) {
        let storage = session.storage.clone();
        let existing = session.config["existingInstall"] == true;
        cx.spawn(async move |this, cx| {
            let upgraded = cx
                .background_spawn(async move { crate::update::seen::claim(&storage, existing) })
                .await;
            if !upgraded {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            if this
                .update(cx, |s, cx| {
                    s.update_notice = Notice::Brief;
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            cx.background_executor()
                .timer(Duration::from_secs(12))
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.update_notice == Notice::Brief {
                    s.update_notice = Notice::Hidden;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn upgrade_card(
        &self,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let brief = self.update_notice == Notice::Brief;
        div()
            .id("upgrade-notice")
            .absolute()
            .bottom(px(44.))
            .right(px(16.))
            .w(px(356.))
            .max_w(relative(0.94))
            .occlude()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_xl()
            .shadow_lg()
            .bg(p.group)
            .border_1()
            .border_color(p.edge)
            .px_4()
            .py_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(glyph("\u{e945}").text_color(p.active).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} {VERSION}", t("已更新到", "Updated to"))),
                    )
                    .child(
                        icon_button("dismiss-update", "\u{e711}", p)
                            .aria_label(t("关闭", "Close"))
                            .tooltip(hint(t("关闭", "Close"), "Esc"))
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.update_notice = Notice::Hidden;
                                cx.notify();
                            })),
                    ),
            )
            .when(!brief, |d| d.child(details(p)))
            .when(brief, |d| {
                d.child(
                    div().flex().justify_end().child(
                        action("read-changes", label(), p, true)
                            .rounded_lg()
                            .on_click(cx.listener(|s, _, _, cx| {
                                if available() {
                                    s.update_notice = Notice::Details;
                                } else {
                                    // Newer builds without bundled notes still offer
                                    // an explicit route to the public changelog.
                                    s.update_notice = Notice::Hidden;
                                    cx.background_spawn(async {
                                        let _ = crate::update::open_page("releases");
                                    })
                                    .detach();
                                }
                                cx.notify();
                            })),
                    ),
                )
            })
    }
}
