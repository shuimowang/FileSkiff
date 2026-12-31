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
    VERSION == "2.0.0-preview.158"
}

pub(super) fn label() -> &'static str {
    t("看改了什么", "What’s new")
}

pub(super) fn details(p: Palette) -> Div {
    let items = [
        (
            "\u{e9d9}",
            t(
                "桌面「监控动态」与「文件夹监控」共用规则和变化记录，清空记录后两边同时更新。",
                "Folder activity now shares rules and history with Folder monitor. Clearing history updates both views.",
            ),
        ),
        (
            "\u{e8b7}",
            t(
                "点击组件中的目录切换规则。选择新文件夹会创建静默监控，可在主窗口编辑。",
                "Click the folder name to switch rules. New folders get a silent rule you can edit in the main window.",
            ),
        ),
        (
            "\u{e769}",
            t(
                "选定一条规则后，可右键暂停或恢复监控。移除组件会保留规则。",
                "Right-click a selected rule to pause or resume monitoring. Removing the widget keeps the rule.",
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
