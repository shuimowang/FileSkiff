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
    VERSION == "2.0.0-preview.166"
}

pub(super) fn label() -> &'static str {
    t("看改了什么", "What’s new")
}

pub(super) fn details(p: Palette) -> Div {
    let items = [
        (
            "\u{e8b7}",
            t(
                "Chrome 和 Edge 打开文件、选择文件夹或另存为时，青屿会提前准备窗口。",
                "FileSkiff prepares the picker earlier when Chrome or Edge opens a file, folder or save dialog.",
            ),
        ),
        (
            "\u{e74e}",
            t(
                "图片另存为时，会等浏览器填入建议文件名，避免过早显示空白名称。",
                "When saving an image, the picker waits for the browser to supply the suggested file name.",
            ),
        ),
        (
            "\u{e72c}",
            t(
                "每次打开都重新核对目录、文件类型和是否允许多选。",
                "The picker checks the folder, file types and selection mode for each request.",
            ),
        ),
        (
            "\u{e7f8}",
            t(
                "选择器闲置后会自动退出。内存紧张时会更早释放资源。",
                "The picker shuts down when idle, sooner if memory is low.",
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
