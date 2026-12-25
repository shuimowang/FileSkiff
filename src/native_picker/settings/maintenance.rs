//! Only the installed file and verified versions from its own cache are candidates.
use super::super::view::action;
use super::*;
use crate::packages::{self, Package};

pub(super) struct Maintenance {
    path: Option<String>,
    managed: bool,
    selected: BTreeSet<String>,
    packages: Vec<Package>,
    summary: String,
    pub(super) confirm: bool,
}
impl Maintenance {
    pub(super) fn new() -> Self {
        let path = std::env::current_exe().ok();
        Self {
            managed: path.as_deref().is_some_and(crate::update::managed_path),
            path: path.and_then(|p| p.to_str().map(str::to_owned)),
            selected: BTreeSet::new(),
            packages: vec![],
            summary: String::new(),
            confirm: false,
        }
    }
}

fn heading(label: &'static str, icon: &'static str, p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(13.))
        .text_color(p.ink)
        .child(glyph(icon).text_color(p.dim))
        .child(label)
}
fn box_view(p: Palette) -> Div {
    card(p)
        .py_3()
        .gap_2()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(p.dim)
}

impl Settings {
    pub(super) fn scan(&mut self, remove: bool, cx: &mut Context<Self>) {
        if self.busy(cx)
            || !self.roots.is_empty()
            || !self.maintenance.managed
            || self.page != "maintenance"
        {
            return;
        }
        let op = &mut self.maintenance;
        let keys: Vec<_> = op
            .packages
            .iter()
            .filter(|x| remove && x.eligible && op.selected.contains(&x.id))
            .map(|x| x.id.clone())
            .collect();
        if remove && keys.is_empty() {
            return;
        }
        self.pending = true;
        self.error.clear();
        op.confirm = false;
        op.selected.clear();
        op.summary = t("正在读取…", "Loading…").into();
        cx.notify();
        let task = cx.background_spawn(async move {
            let report = if remove {
                Some(packages::remove(&keys))
            } else {
                None
            };
            (report, packages::list())
        });
        cx.spawn(async move |this, cx| {
            let (report, result) = task.await;
            let _ = this.update(cx, |s, cx| {
                s.pending = false;
                let op = &mut s.maintenance;
                op.packages = result.unwrap_or_else(|e| {
                    s.error = e;
                    vec![]
                });
                op.summary = match report {
                    Some(Err(e)) => e,
                    Some(Ok(r)) => format!(
                        "{} {} · {:.1} MiB    {} {}",
                        t("已清理", "Removed"),
                        r.removed,
                        r.bytes as f64 / 1048576.,
                        t("保留", "Keep"),
                        r.skipped
                    ),
                    None if op.packages.is_empty() => {
                        t("没有旧版安装包。", "No older copies found.").into()
                    }
                    None => t(
                        "仅可清理已验证且无引用的旧版。",
                        "Only verified, unreferenced copies can be removed.",
                    )
                    .into(),
                };
                if s.close_pending {
                    s.close(cx)
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn maintenance(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let m = &self.maintenance;
        let scoped = !self.roots.is_empty();
        let active = !scoped && !self.busy(cx);
        let mut exe = box_view(p).child(heading(t("程序路径", "Executable path"), "\u{e8de}", p));
        if let Some(file) = m.path.clone() {
            let tip = file.clone();
            exe = exe.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("current-path")
                            .flex_1()
                            .min_w_0()
                            .line_clamp(4)
                            .overflow_hidden()
                            .child(file.clone())
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx)),
                    )
                    .child(
                        icon_button("copy-maintenance", "\u{e8c8}", p)
                            .tooltip(|w, cx| {
                                Tooltip::new(t("复制程序路径", "Copy program path")).build(w, cx)
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(file.clone()))
                            })),
                    )
                    .child(
                        action("locate-exe", t("定位", "Locate"), p, false)
                            .when(!scoped, |d| {
                                d.on_click(cx.listener(|s, _, _, cx| {
                                    if let Some(exe) = &s.maintenance.path {
                                        let mut cmd = Command::new(exe);
                                        cmd.arg("--select")
                                            .arg(exe)
                                            .stdin(Stdio::null())
                                            .stdout(Stdio::null())
                                            .stderr(Stdio::null());
                                        if let Err(e) = cmd.spawn() {
                                            s.error(e.to_string(), cx)
                                        }
                                    }
                                }))
                            })
                            .when(scoped, |d| d.opacity(0.5)),
                    ),
            );
        } else {
            exe = exe.child(t(
                "无法获取程序路径。",
                "The executable path is unavailable.",
            ));
        }
        let mut old=box_view(p).child(div().flex().items_center().justify_between()
            .child(heading(t("旧版安装包","Old versions"),"\u{e7b8}",p))
            .when(m.managed && active,|d|d.child(icon_button("scan-old","\u{e72c}",p).tooltip(crate::native_picker::view::hint(t("重新检查", "Recheck"), "")).on_click(cx.listener(|s,_,_,cx|s.scan(false,cx))))))
            .child(if m.managed {t("新版启动后，自动清理此动作中已验证且不再使用的旧版。","After startup, the app removes verified, unused older copies from this action.")}
            else{t("独立版更新后，下次启动时自动移除已验证的旧程序。","Portable updates remove the verified previous copy on the next launch.")});
        if m.managed && !scoped {
            for (index, row) in m.packages.iter().enumerate() {
                let key = row.id.clone();
                let checked = m.selected.contains(&key);
                let tooltip = row.path.clone();
                let subtitle = if row.eligible {
                    format!("{:.1} MiB", row.bytes as f64 / 1048576.)
                } else {
                    match row.reason {
                        "busy" => t("正在使用", "In use"),
                        "referenced" => t("仍有引用", "Referenced"),
                        "unverified" => t("未验证", "Unverified"),
                        _ => t("已保护", "Protected"),
                    }
                    .to_owned()
                };
                old = old.child(
                    div()
                        .id(("package", index))
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(format!("FileSkiff  {}", row.version)),
                        )
                        .child(subtitle)
                        .child(
                            Switch::new(("select-old", index))
                                .checked(checked)
                                .disabled(!active || !row.eligible)
                                .color(p.active)
                                .accessibility_label(row.name.clone())
                                .on_change(cx.listener(move |s, check: &bool, _, cx| {
                                    if *check {
                                        s.maintenance.selected.insert(key.clone());
                                    } else {
                                        s.maintenance.selected.remove(&key);
                                    }
                                    cx.notify();
                                })),
                        )
                        .tooltip(move |w, cx| Tooltip::new(tooltip.clone()).build(w, cx)),
                );
            }
            old = old.child(m.summary.clone());
            if active && !m.selected.is_empty() {
                old = old.child(
                    div().flex().child(
                        action("remove-old", t("清理所选", "Remove selected"), p, false)
                            .on_click(cx.listener(|s, _, _, cx| s.scan(true, cx))),
                    ),
                );
            }
        }
        let wizard=box_view(p).child(heading(t("卸载青屿","Uninstall FileSkiff"),"\u{e74d}",p))
            .child(t("关闭此窗口后打开卸载向导。可保留个人设置，也可清除设置、最近访问记录、监控规则、复制恢复记录和密码。","This window will close. The wizard lets you keep preferences or erase them along with recent history, monitor rules, copy recovery records and passwords."))
            .when(m.managed, |d|d.child(t("会保留 Quicker 动作，再次运行动作将重新下载。","The Quicker action stays installed. Running it downloads the app again.")))
            .when(scoped, |d|d.child(t("独立索引范围内仅可查看，此处不会更改 Windows 或后台设置。","System and background settings are read-only in a separate index scope.")))
            .when(active,|d|d.child(div().flex().gap_2().mt_1().when(m.confirm,|d|d.child(action("abort-exit",t("取消","Cancel"),p,false)
                .on_click(cx.listener(|s,_,_,cx|{s.maintenance.confirm=false;cx.notify()}))))
                .child(action("uninstall",if m.confirm{t("关闭窗口并继续","Close window and continue")}else{t("打开卸载向导","Open uninstall wizard")},p,false)
                    .text_color(p.danger).on_click(cx.listener(|s,_,_,cx|{
                        if s.page!="maintenance" || !s.roots.is_empty() || s.busy(cx){return}
                        if std::mem::take(&mut s.maintenance.confirm){cx.emit(Event::Uninstall)}else{s.maintenance.confirm=true;}
                        cx.notify();
                    })))));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(exe)
            .child(old)
            .child(wizard)
    }
}
