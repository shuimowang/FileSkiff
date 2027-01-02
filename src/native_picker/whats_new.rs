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
    VERSION == "2.0.0-preview.168"
}

pub(super) fn label() -> &'static str {
    t("看改了什么", "What’s new")
}

pub(super) fn details(p: Palette) -> Div {
    let items = [
        (
            "\u{e8b7}",
            t(
                "桌面和文件夹组件之间拖放，跨盘也默认移动。按住 Ctrl 拖放可复制。",
                "Dragging between the desktop and folder widgets now moves files even across drives. Hold Ctrl to copy.",
            ),
        ),
        (
            "\u{e8c8}",
            t(
                "拖动时，指针旁会显示操作和项目数量。松开 Ctrl 即可切回移动。",
                "A label beside the pointer shows the action and item count. Release Ctrl to switch back to moving.",
            ),
        ),
        (
            "\u{e71b}",
            t(
                "同名时仍可选择替换、保留两者或跳过。从暂存、监控动态和固定搜索结果拖出时保留原文件。",
                "For name conflicts, choose Replace, Keep both or Skip. Dragging from the shelf, activity or pinned searches keeps the original.",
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
