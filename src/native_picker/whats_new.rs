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
    VERSION == "2.0.0-preview.159"
}

pub(super) fn label() -> &'static str {
    t("看改了什么", "What’s new")
}

pub(super) fn details(p: Palette) -> Div {
    let items = [
        (
            "\u{e74e}",
            t(
                "Chrome 和 Edge 的「图片另存为」现在能从下载目录直接进入青屿。",
                "Save image as in Chrome and Edge now opens FileSkiff when starting in Downloads.",
            ),
        ),
        (
            "\u{e8b7}",
            t(
                "打开文件、选择文件夹和另存为都能识别桌面、下载、文档和图片等常用位置。",
                "Open, Select Folder and Save As recognize Desktop, Downloads, Documents, Pictures and other common locations.",
            ),
        ),
        (
            "\u{e73e}",
            t(
                "保存时保留原应用建议的文件名和格式，重名覆盖仍由原应用确认。",
                "The picker keeps the suggested name and file type. The original app handles overwrite confirmation.",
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
