//! Display build information and local status on entry. Network requests and
//! external navigation require separate, explicit clicks from the user.
mod modules;
use super::super::view::{Palette, action, glyph, icon_button};
use crate::{i18n::t, update};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use modules::ModuleCard;
use std::{sync::Arc, time::Duration};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

enum Check {
    Idle,
    Checking,
    Finished(Result<(String, bool, Option<u64>), String>),
    Downloading(u8),
    Installed,
}

pub(super) struct About {
    dark: bool,
    logo: Arc<Image>,
    modules: Option<Entity<ModuleCard>>,
    path: Option<String>,
    state: Check,
    updater: Option<Arc<update::Updater>>,
    read_only: bool,
    confirm: bool,
    show_changes: bool,
    copied: Option<&'static str>,
    copy_id: u64,
    link_error: Option<String>,
}

impl About {
    pub(super) fn new(dark: bool, read_only: bool, _: &mut Context<Self>) -> Self {
        Self {
            dark,
            modules: None,
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Ico,
                include_bytes!("../../../assets/FileSkiff.ico").to_vec(),
            )),
            path: std::env::current_exe()
                .ok()
                .and_then(|p| p.into_os_string().into_string().ok()),
            state: Check::Idle,
            read_only,
            updater: None,
            confirm: false,
            show_changes: false,
            copied: None,
            copy_id: 0,
            link_error: None,
        }
    }
    pub(super) fn leave(&mut self) {
        self.modules = None;
        self.show_changes = false;
    }
    pub(super) fn select(&mut self, dark: bool, cx: &mut Context<Self>) {
        self.modules = Some(cx.new(|cx| ModuleCard::new(dark, cx)));
        self.dark = dark;
        self.confirm = false;
        self.copied = None;
        self.link_error = None;
        if matches!(self.state, Check::Finished(Err(_))) {
            self.state = Check::Idle;
        }
        cx.notify();
    }
    pub(super) fn busy(&self) -> bool {
        matches!(self.state, Check::Downloading(_))
    }
    fn check(&mut self, cx: &mut Context<Self>) {
        if self.busy() || matches!(self.state, Check::Checking | Check::Installed) {
            return;
        }
        self.updater = None;
        self.confirm = false;
        self.state = Check::Checking;
        self.link_error = None;
        cx.notify();
        let scoped = self.read_only;
        let (sender, receiver) = async_channel::bounded(101);
        let task = cx.background_spawn(async move {
            let updater = Arc::new(update::Updater::new(sender, scoped));
            let reply = updater.check();
            (updater, reply)
        });
        cx.spawn(async move |this, cx| {
            let (updater, result) = task.await;
            let _ = this.update(cx, |s, cx| {
                if matches!(result, Ok((_, true, Some(_)))) {
                    s.updater = Some(updater);
                }
                s.state = Check::Finished(result);
                cx.notify();
            });
            while let Ok(percent) = receiver.recv().await {
                if this
                    .update(cx, |s, cx| {
                        if s.busy() {
                            s.state = Check::Downloading(percent);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    fn install(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Check::Finished(Ok((version, true, Some(_)))) = &self.state else {
            return;
        };
        if !self.confirm {
            self.confirm = true;
            cx.notify();
            return;
        }
        let Some(updater) = self.updater.clone() else {
            return;
        };
        let version = version.clone();
        self.confirm = false;
        self.state = Check::Downloading(0);
        let task = cx.background_spawn(async move { updater.install(&version) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.updater = None;
                s.state = match result {
                    Ok(()) => Check::Installed,
                    Err(e) => Check::Finished(Err(e)),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn open(&mut self, page: &'static str, cx: &mut Context<Self>) {
        self.link_error = None;
        let task = cx.background_spawn(async move { update::open_page(page) });
        cx.spawn(async move |this, cx| {
            if let Err(message) = task.await {
                let _ = this.update(cx, |s, cx| {
                    s.link_error = Some(message);
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
    fn copy(
        &self,
        id: &'static str,
        title: &'static str,
        value: &str,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let copied = self.copied == Some(id);
        let value = value.to_owned();
        icon_button(id, if copied { "\u{e73e}" } else { "\u{e8c8}" }, p)
            .text_color(if copied { p.active } else { p.dim })
            .tooltip(move |w, cx| {
                Tooltip::new(if copied {
                    t("已复制", "Copied")
                } else {
                    title
                })
                .build(w, cx)
            })
            .on_click(cx.listener(move |s, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                s.copied = Some(id);
                s.copy_id = s.copy_id.wrapping_add(1);
                let token = s.copy_id;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(1400))
                        .await;
                    let _ = this.update(cx, |s, cx| {
                        if s.copy_id == token {
                            s.copied = None;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }))
    }
    fn status(&self) -> String {
        match &self.state {
            Check::Idle if env!("CARGO_PKG_VERSION_PRE").is_empty() => {
                t("手动检查正式版。", "Check for stable releases.").to_owned()
            }
            Check::Idle => t(
                "手动检查正式版和预发布版。",
                "Check for stable and preview releases.",
            )
            .to_owned(),
            Check::Checking => {
                t("正在检查 GitHub 上的版本…", "Checking GitHub for updates…").to_owned()
            }
            Check::Downloading(percent) => format!(
                "{}   {percent}%",
                t("正在下载并校验…", "Downloading and verifying…")
            ),
            Check::Installed => t(
                "更新已安装，退出托盘后重新打开青屿即可使用新版。",
                "Update installed. Quit from the tray and reopen FileSkiff.",
            )
            .to_owned(),
            Check::Finished(Err(error)) => error.clone(),
            Check::Finished(Ok((version, true, _))) => {
                format!("{} {version}", t("发现新版本", "New version available:"))
            }
            Check::Finished(Ok((version, false, _))) if version == CURRENT => {
                t("已是最新版本。", "You’re up to date.").to_owned()
            }
            Check::Finished(Ok((version, false, _))) => format!(
                "{} {version}",
                t(
                    "暂无可用更新。GitHub 最新版本为",
                    "No newer version available. Latest on GitHub:"
                )
            ),
        }
    }
}
fn card(p: Palette) -> Div {
    super::card(p).py_3().gap_2()
}
fn title(text: &'static str, p: Palette) -> Div {
    div()
        .text_color(p.ink)
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(13.))
        .child(text)
}
impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let version = format!("{}  {CURRENT}", t("当前版本", "Current version"));
        let identity = card(p).child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(img(self.logo.clone()).size(px(42.)).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    title(t("青屿 · FileSkiff", "FileSkiff"), p).text_size(px(15.)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .px_2()
                                        .rounded_md()
                                        .bg(p.soft)
                                        .text_color(p.active)
                                        .child(env!("CARGO_PKG_LICENSE")),
                                ),
                        )
                        .child(version)
                        .when(super::super::whats_new::available(), |d| {
                            d.child(
                                div().flex().child(
                                    div()
                                        .id("about-whats-new")
                                        .role(Role::Button)
                                        .cursor_pointer()
                                        .text_color(p.active)
                                        .hover(|d| d.underline())
                                        .child(if self.show_changes {
                                            t("收起更新内容", "Hide changes")
                                        } else {
                                            super::super::whats_new::label()
                                        })
                                        .on_click(cx.listener(|s, _, _, cx| {
                                            s.show_changes = !s.show_changes;
                                            cx.notify();
                                        })),
                                ),
                            )
                        }),
                )
                .child(self.copy(
                    "copy-version",
                    t("复制版本号", "Copy version"),
                    CURRENT,
                    p,
                    cx,
                )),
        );
        let checking = matches!(
            self.state,
            Check::Checking | Check::Downloading(_) | Check::Installed
        );
        let bytes = match self.state {
            Check::Finished(Ok((_, true, bytes))) => bytes,
            _ => None,
        };
        let managed = self
            .path
            .as_ref()
            .is_some_and(|path| update::managed_path(std::path::Path::new(path)));
        let color = match self.state {
            Check::Finished(Err(_)) => p.danger,
            Check::Finished(Ok((_, true, _))) => p.active,
            _ => p.dim,
        };
        let update = card(p)
            .child(title(t("版本更新", "Updates"), p))
            .child(div().text_color(color).child(self.status()))
            .when_some(bytes, |d, n| {
                d.child(format!(
                    "FileSkiff.exe  ·  {:.1} MiB  ·  SHA-256",
                    n as f64 / 1048576.
                ))
            })
            .when(self.confirm, |d| {
                d.child(t(
                    "校验成功后将替换当前程序，个人设置会保留。",
                    "After verification, replace this copy and keep your preferences.",
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .mt_1()
                    .when(bytes.is_some(), |d| {
                        d.child(
                            action(
                                "about-install",
                                if self.confirm {
                                    t("确认更新", "Confirm update")
                                } else {
                                    t("下载并更新", "Download and update")
                                },
                                p,
                                true,
                            )
                            .on_click(cx.listener(|s, _, _, cx| s.install(cx))),
                        )
                    })
                    .when(self.busy() || self.confirm, |d| {
                        d.child(
                            action("about-stop", t("取消", "Cancel"), p, false).on_click(
                                cx.listener(|s, _, _, cx| {
                                    if s.busy()
                                        && let Some(updater) = s.updater.clone()
                                    {
                                        cx.background_spawn(async move { updater.cancel() })
                                            .detach();
                                    }
                                    s.confirm = false;
                                    cx.notify();
                                }),
                            ),
                        )
                    })
                    .when(
                        managed && matches!(self.state, Check::Finished(Ok((_, true, _)))),
                        |d| {
                            d.child(
                                action("about-managed", t("更新动作", "Update action"), p, false)
                                    .on_click(cx.listener(|s, _, _, cx| s.open("quicker", cx))),
                            )
                        },
                    )
                    .child(
                        action("about-check", t("检查更新", "Check for updates"), p, true)
                            .when(checking, |b| b.opacity(0.5))
                            .when(!checking, |b| {
                                b.on_click(cx.listener(|s, _, _, cx| s.check(cx)))
                            }),
                    )
                    .child(
                        action("about-releases", t("发布页", "Releases"), p, false)
                            .gap_2()
                            .child(glyph("\u{e8a7}").text_size(px(13.)))
                            .on_click(cx.listener(|s, _, _, cx| s.open("releases", cx))),
                    ),
            );
        let info_row = |label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(div().w(px(140.)).flex_none().text_color(p.ink).child(label))
        };
        let project = info_row(t("GitHub 开源地址", "GitHub repository"))
            .child(
                div()
                    .id("about-repository")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .text_color(p.active)
                    .child(REPOSITORY)
                    .tooltip(|w, cx| Tooltip::new(REPOSITORY).build(w, cx))
                    .on_click(cx.listener(|s, _, _, cx| s.open("repository", cx))),
            )
            .child(self.copy(
                "copy-repo",
                t("复制地址", "Copy address"),
                REPOSITORY,
                p,
                cx,
            ));
        let mut path = info_row(t("程序路径", "Executable path"));
        if let Some(exe) = &self.path {
            let hint = exe.clone();
            path = path
                .child(
                    div()
                        .id("about-exe")
                        .flex_1()
                        .min_w_0()
                        .line_clamp(3)
                        .overflow_hidden()
                        .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx))
                        .child(exe.clone()),
                )
                .child(self.copy(
                    "copy-exe",
                    t("复制程序路径", "Copy program path"),
                    exe,
                    p,
                    cx,
                ));
        } else {
            path = path.child(div().flex_1().min_w_0().child(t(
                "无法获取程序路径。",
                "The executable path is unavailable.",
            )));
        }
        let details = card(p)
            .py_2()
            .gap_1()
            .child(project)
            .child(div().h(px(1.)).bg(p.divider))
            .child(path);
        div()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .w_full()
            .gap_3()
            .text_color(p.dim)
            .text_size(px(13.))
            .line_height(px(19.))
            .child(identity)
            .when(self.show_changes, |d| {
                d.child(card(p).child(super::super::whats_new::details(p)))
            })
            .children(self.modules.clone())
            .child(update)
            .child(details)
            .when_some(self.link_error.clone(), |d, error| {
                d.child(div().text_color(p.danger).child(error))
            })
    }
}
