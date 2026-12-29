use super::super::view::{command_icon, hint};
use super::*;
use crate::desktop_data::{SavedSearch, pin_search};

fn need_filter() -> &'static str {
    t(
        "输入关键词或选择筛选条件后即可固定。",
        "Enter a keyword or choose a filter to pin this search.",
    )
}

impl Browser {
    pub(super) fn pin_control(&self, q: &Query, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let title = t("固定到桌面", "Pin to desktop");
        let can_pin = !self.search.pinning
            && (!self.filter.read(cx).value().trim().is_empty() || q.condition_count() > 0);
        let tip = if self.search.pinning {
            t("正在固定…", "Pinning…")
        } else if can_pin {
            t(
                "将搜索条件固定到青屿桌面",
                "Pin this search to the FileSkiff desktop",
            )
        } else {
            need_filter()
        };
        command_icon("pin-search", "\u{e718}", p, can_pin, false)
            .aria_label(title)
            .role(Role::Button)
            .when(
                self.pane_width
                    > if crate::i18n::tag() == "en" {
                        896.
                    } else {
                        785.
                    },
                |b| b.w_auto().px_2().gap_1p5().text_size(px(12.)).child(title),
            )
            .tooltip(hint(tip, if can_pin { "Ctrl+Shift+P" } else { "" }))
            .when(can_pin, |b| {
                b.on_click(cx.listener(|s, _, _, cx| {
                    cx.stop_propagation();
                    s.pin_to_desktop(cx)
                }))
            })
    }

    pub(super) fn pin_to_desktop(&mut self, cx: &mut Context<Self>) {
        if self.search.pinning
            || self.session.mode != super::super::Mode::Browse
            || self.source != "search"
        {
            return;
        }
        let term = self.filter.read(cx).value().trim().to_owned();
        let q = self.search.snapshot(cx);
        let hidden = self.session.show_hidden;
        let req = q.request(&term, &self.session.path, hidden).and_then(|r| {
            let mut rule = r.ok_or_else(|| need_filter().to_owned())?;
            rule["showProtected"] = json!(hidden && self.session.options.protected);
            SavedSearch::new(rule, q.date)
        });
        let rule = match req {
            Ok(v) => v,
            Err(message) => {
                self.notify_operation(message, true, cx);
                return;
            }
        };
        let mut parts = Vec::new();
        if !term.is_empty() {
            parts.push(term.chars().take(72).collect::<String>())
        }
        if q.kind == 2 {
            parts.push(t("文件夹", "Folders").into())
        } else if !q.groups.is_empty() {
            parts.push(
                q.groups
                    .iter()
                    .take(3)
                    .map(|i| types()[*i])
                    .collect::<Vec<_>>()
                    .join(" / "),
            );
        } else if !q.extra.trim().is_empty() {
            parts.push(q.extra.trim().chars().take(32).collect())
        } else if q.kind == 1 {
            parts.push(t("文件", "Files").into())
        }
        if (1..=6).contains(&q.date) {
            parts.push(dates()[q.date].into())
        }
        if (1..=6).contains(&q.size) {
            parts.push(sizes()[q.size].into())
        }
        if parts.is_empty() {
            parts.push(t("固定搜索", "Pinned search").into())
        }
        if !matches!(q.scope, Scope::All) {
            parts.push(q.scope.caption(&self.session.path, ""))
        }
        let title = parts.join(" · ");
        let storage = self.session.storage.clone();
        self.search.pinning = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if !crate::window_context::ordinary_client() {
                        return Err(t(
                            "请以普通权限运行青屿。",
                            "Run FileSkiff without elevation.",
                        )
                        .to_owned());
                    }
                    // Adding a user-initiated layout item does not activate the
                    // desktop, change its owner, or write any Windows setting.
                    let enabled = crate::preferences::background(&storage)?["desktop"] == true;
                    let pin = pin_search(&storage, &title, rule)?;
                    Ok(if !enabled {
                        t(
                            "搜索已保存。请在「设置 → 青屿桌面」开启桌面。",
                            "Search saved. Enable FileSkiff desktop in Settings.",
                        )
                    } else if pin.hidden {
                        t(
                            "搜索已保存。双击桌面空白处即可显示组件。",
                            "Search saved. Double-click the desktop background to show widgets.",
                        )
                    } else if pin.added {
                        t(
                            "已将搜索固定到青屿桌面。",
                            "Search pinned to the FileSkiff desktop.",
                        )
                    } else {
                        t("此搜索已在桌面上。", "This search is already pinned.")
                    })
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                s.search.pinning = false;
                match result {
                    Ok(msg) => s.notify_operation(msg.to_owned(), false, cx),
                    Err(e) => s.notify_operation(e, true, cx),
                }
            });
        })
        .detach()
    }
}
