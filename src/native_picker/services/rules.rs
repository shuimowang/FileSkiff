use super::*;
use gpui_component::switch::Switch;

// The log survives subsequent moves and removals. Never run a changed file
// or select a different item that has reused a deleted file's old name.
fn locate_change<'a>(path: &'a Path, folder: &'a Path, deleted: bool) -> Option<(&'a Path, bool)> {
    if !path.is_absolute() || !folder.is_absolute() {
        return None;
    }
    if !deleted && std::fs::symlink_metadata(path).is_ok() {
        return Some((path, true));
    }
    path.ancestors()
        .skip(1)
        .take_while(|p| crate::index::within(p, folder))
        .find(|p| p.is_dir())
        .or_else(|| folder.is_dir().then_some(folder))
        .map(|p| (p, false))
}

pub(super) fn request(session: &Session, args: Value) -> Result<Value, String> {
    let scoped = !session.roots.is_empty();
    let target = if scoped {
        std::env::current_exe().ok()
    } else {
        crate::packages::desktop::launcher(None)
    };
    let owner = crate::preferences::background(&session.storage)?;
    if target.is_none()
        || (!owner.is_null() && owner["owner"].as_str().map(Path::new) != target.as_deref())
    {
        return Err(t(
            "后台功能已由另一份青屿管理。",
            "Another copy of FileSkiff manages background features.",
        )
        .into());
    }
    if args["action"] == "save" && args["enabled"] == true {
        let folder = Path::new(string(&args, "folder"));
        if !folder.is_absolute() || !folder.is_dir() {
            return Err(t("请选择要监控的文件夹。", "Choose a folder to monitor.").into());
        }
    }
    crate::background::Profile::new(session.storage.clone(), session.roots.clone(), target)
        .monitor(&args)
}
fn changes() -> [(u64, &'static str, &'static str); 4] {
    [
        (1, "Created", t("新建", "Created")),
        (2, "Deleted", t("删除", "Deleted")),
        (4, "Changed", t("修改", "Changed")),
        (8, "Renamed", t("重命名", "Renamed")),
    ]
}
fn flags(rule: &Value) -> u64 {
    rule["events"].as_u64().unwrap_or_default()
}
fn detail(rule: &Value) -> String {
    let mut names = changes()
        .into_iter()
        .filter_map(|(bit, _, label)| (flags(rule) & bit != 0).then_some(label))
        .collect::<Vec<_>>();
    if rule["recursive"] == true {
        names.push(t("包含子文件夹", "Include subfolders"))
    }
    if rule["quiet"] == true {
        names.push(t("静默记录", "Log only"))
    } else if crate::monitor::is_clipboard_action(string(rule, "actionId")) {
        names.push(t("剪贴板通知", "Clipboard notification"))
    } else {
        if rule["notify"] == true {
            names.push("Windows")
        }
        if !string(rule, "actionId").is_empty() {
            names.push("Quicker")
        }
    }
    names.join(" · ")
}
impl Panel {
    pub(super) fn edit_rule(
        &mut self,
        rule: Option<Value>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        self.rule_origin = self.page;
        self.rule = rule.unwrap_or_else(|| {
            json!({
                "events":15, "enabled":true, "notify":true, "recursive":false, "folder":self.folder,
                "actionId":crate::monitor::CLIPBOARD_ACTION
            })
        });
        set(&self.rule_path, string(&self.rule, "folder"), w, cx);
        set(&self.action_id, string(&self.rule, "actionId"), w, cx);
        self.focus.focus(w, cx);
        self.change(Page::Edit, cx)
    }
    fn rule_switch(
        &self,
        key: &'static str,
        title: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        line().child(div().flex_1().child(title)).child(
            Switch::new(key)
                .checked(self.rule[key] == true)
                .color(p.active)
                .disabled(self.pending)
                .accessibility_label(title)
                .on_change(cx.listener(move |s, enabled: &bool, _, cx| {
                    s.rule[key] = json!(enabled);
                    cx.notify()
                })),
        )
    }
    pub(super) fn edit_form(&self, p: Palette, cx: &mut Context<Self>) -> (Div, Div) {
        let mut checks = line().flex_wrap();
        let mask = flags(&self.rule);
        for (bit, _, name) in changes() {
            let checked = mask & bit != 0;
            let label = if checked {
                format!("✓  {name}")
            } else {
                name.to_owned()
            };
            checks = checks.child(button(("event", bit as usize), label, p, checked).on_click(
                cx.listener(move |s, _, _, cx| {
                    if !s.pending {
                        s.rule["events"] = json!(flags(&s.rule) ^ bit);
                        cx.notify()
                    }
                }),
            ));
        }
        let title = if self.rule["key"].is_null() {
            t("添加文件夹", "Add folder")
        } else {
            Page::Edit.label()
        };
        let body = col().child(caption(title))
            .child(self.destination(&self.rule_path, t("文件夹", "Folder"), p, cx))
            .child(card(p)
                .child(caption(t("记录事件", "Events")))
                .child(checks)
                .child(self.rule_switch("recursive", t("包含子文件夹", "Include subfolders"), p, cx))
                .child(self.rule_switch("enabled", t("启用", "Enable"), p, cx))
                .child(self.rule_switch("quiet", t("静默记录","Log only"),p,cx)))
            .when(self.rule["quiet"]==true, |body|body.child(note(t(
                "保留变化记录，暂停通知和动作。已映射的文件夹仍可在桌面标记新文件。",
                "Keep the log and pause notifications and actions. Mapped folders can still highlight new items on the desktop."
            ),p)))
            .when(self.rule["quiet"]!=true, |body|body.child(line()
                .child(input(&self.action_id, t("变化时运行 Quicker 动作（可选）", "Run a Quicker action on changes (optional)"), p))
                .child(button("use-clipboard", t("剪贴板通知", "Clipboard notification"), p, false)
                    .on_click(cx.listener(|s, _, w, cx| {
                        if !s.pending {
                            set(&s.action_id, crate::monitor::CLIPBOARD_ACTION, w, cx);
                        }
                    }))))
            .child(note(t(
                "剪贴板动作接收 Notify: 和文件路径，其他动作接收 JSON。只填写信任的动作 ID，留空可关闭联动。",
                "Clipboard receives Notify: and file paths. Other actions receive JSON. Use a trusted action ID or leave it blank to disable."
            ), p))
            .child(self.rule_switch("notify", t(
                "Windows 通知（使用剪贴板动作时仅在调用失败后提醒）",
                "Windows notifications (only on failure for the Clipboard action)"
            ), p, cx)));
        let actions = line()
            .child(
                button("back", t("取消", "Cancel"), p, false)
                    .on_click(cx.listener(|s, _, _, cx| s.change(s.rule_origin, cx))),
            )
            .child(
                action("rule-save", t("保存规则", "Save rule"), p, true).on_click(cx.listener(
                    |s, _, w, cx| {
                        let mut args = s.rule.clone();
                        if args["ruleId"].is_string() {
                            args["expectedRuleId"] = args["ruleId"].clone();
                        }
                        args["action"] = "save".into();
                        args["folder"] = value(&s.rule_path, cx).into();
                        args["actionId"] = value(&s.action_id, cx).into();
                        if flags(&args) == 0 {
                            return s.fail(
                                t(
                                    "请至少勾选一种文件变化。",
                                    "Select at least one type of file change.",
                                ),
                                cx,
                            );
                        }
                        s.submit(Op::Monitor, args, false, w, cx)
                    },
                )),
            );
        (body, actions)
    }
    fn monitor_history(&self, mut body: Div, p: Palette, cx: &mut Context<Self>) -> Div {
        let entries = array(&self.rules, "events");
        if entries.is_empty() {
            if self.rules.is_null() || !string(&self.rules, "problem").is_empty() {
                return body;
            }
            let empty = array(&self.rules, "rules").is_empty();
            return body.child(
                col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(glyph("\u{e9d9}").text_size(px(28.)).text_color(p.subtle))
                    .child(caption(if empty {
                        t(
                            "添加文件夹后，这里会显示最新变化",
                            "Add a folder to see its latest changes here",
                        )
                    } else {
                        t("暂无变化记录", "No activity yet.")
                    }))
                    .child(
                        note(
                            if empty {
                                self.folder.clone()
                            } else {
                                t(
                                    "关闭窗口后继续监控，从托盘退出青屿时停止",
                                    "Monitoring continues until you quit FileSkiff from the tray",
                                )
                                .into()
                            },
                            p,
                        )
                        .max_w_full()
                        .truncate(),
                    ),
            );
        }
        let mut filters = line().gap_1().flex_shrink_0();
        let mut shown = Vec::with_capacity(entries.len());
        for (bit, kind, name) in std::iter::once((0, "", t("全部", "All"))).chain(changes()) {
            let mut count = 0;
            for (index, entry) in entries.iter().enumerate() {
                if bit == 0 || string(entry, "kind") == kind {
                    count += 1;
                    if bit == self.activity_filter {
                        shown.push(index);
                    }
                }
            }
            let active = self.activity_filter == bit;
            filters = filters.child(
                button(
                    ("activity-type", bit as usize),
                    format!("{name}  {count}"),
                    p,
                    active,
                )
                .px_2()
                .aria_selected(active)
                .when(!active, |b| b.bg(p.bg).text_color(p.dim))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.activity_filter = bit;
                    s.activity_scroll = UniformListScrollHandle::new();
                    s.prompt = None;
                    cx.notify()
                })),
            );
        }
        body = body.child(filters);
        if shown.is_empty() {
            return body.child(note(t("没有符合条件的记录", "No matching entries"), p));
        }
        let rows = uniform_list(
            "monitor-activity",
            shown.len(),
            cx.processor(move |s, range: std::ops::Range<usize>, _, cx| {
                let entries = array(&s.rules, "events");
                range
                    .filter_map(|i| {
                        let entry = entries.get(*shown.get(i)?)?;
                        Some(s.activity_row(entry, p, cx))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .size_full()
        .track_scroll(&self.activity_scroll);
        body.child(
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .border_t_1()
                .border_color(p.divider)
                .child(rows)
                .child(Scrollbar::vertical(&self.activity_scroll).viewport_from_layout()),
        )
    }
    fn activity_row(&self, entry: &Value, p: Palette, cx: &mut Context<Self>) -> Div {
        let kind = string(entry, "kind");
        let index = entry["id"].as_u64().unwrap_or_default() as usize;
        let label = changes()
            .into_iter()
            .find_map(|(_, k, d)| (k == kind).then_some(d))
            .unwrap_or(t("状态", "Status"));
        let accent = match kind {
            "Deleted" => p.danger,
            "Created" => p.active,
            "Renamed" => p.documents,
            "Changed" => p.ink,
            _ => p.warning,
        };
        let time = data::local_timestamp(entry["time"].as_i64(), true);
        let (date, clock) = time.split_once(' ').unwrap_or(("", ""));
        let path = string(entry, "path").to_owned();
        let old = string(entry, "oldPath");
        let leaf = |s: &str| {
            Path::new(s)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(s)
                .to_owned()
        };
        let title = if path.is_empty() {
            string(entry, "note").to_owned()
        } else {
            leaf(&path)
        };
        let folder = Path::new(&path)
            .parent()
            .and_then(|d| d.to_str())
            .unwrap_or(string(entry, "folder"));
        let detail = if old.is_empty() {
            folder.to_owned()
        } else {
            format!("{} → {}   ·   {folder}", leaf(old), title)
        };
        let tip = if path.is_empty() {
            title.clone()
        } else if old.is_empty() {
            path.clone()
        } else {
            format!("{old} → {path}")
        };
        let info = col()
            .gap_0()
            .flex_1()
            .id(("event-info", index))
            .tooltip(view::hint(tip, ""))
            .child(caption(title).truncate())
            .child(note(detail, p).truncate());
        let mut row = line()
            .w_full()
            .overflow_hidden()
            .h(px(56.))
            .pr_3()
            .border_b_1()
            .border_color(p.divider)
            .hover(move |r| r.bg(p.over))
            .child(
                col()
                    .gap_0()
                    .flex_shrink_0()
                    .w(px(87.))
                    .child(caption(clock.to_owned()))
                    .child(note(date.to_owned(), p)),
            )
            .child(
                note(label, p)
                    .w(px(72.))
                    .flex_shrink_0()
                    .text_color(accent)
                    .font_weight(FontWeight::MEDIUM),
            )
            .child(info);
        if !path.is_empty() {
            let folder = string(entry, "folder").to_string();
            let deleted = kind == "Deleted";
            row = row
                .child(
                    button(("event-copy", index), t("复制路径", "Copy path"), p, false).on_click(
                        cx.listener({
                            let copy = path.clone();
                            move |s, _, _, cx| s.copy(copy.clone(), cx)
                        }),
                    ),
                )
                .child(
                    button(("event-open", index), t("定位", "Locate"), p, false).on_click(
                        cx.listener(move |s, _, _, cx| {
                            let target = path.clone();
                            let root = folder.clone();
                            let roots = s.session.roots.clone();
                            let work = cx.background_executor().spawn(async move {
                                let (location, select) =
                                    locate_change(Path::new(&target), Path::new(&root), deleted)
                                        .ok_or_else(|| {
                                            t(
                                                "该位置已经不可用。",
                                                "This location is no longer available.",
                                            )
                                            .to_owned()
                                        })?;
                                spawn_target(&location.to_string_lossy(), &roots, true, select)
                            });
                            cx.spawn(async move |this, cx| {
                                if let Err(err) = work.await {
                                    let _ = this.update(cx, |s, cx| s.fail(err, cx));
                                }
                            })
                            .detach()
                        }),
                    ),
                );
        }
        row
    }
    pub(super) fn monitor_view(&self, p: Palette, cx: &mut Context<Self>) -> (Div, Div) {
        let rules = array(&self.rules, "rules");
        let paused = self.rules["paused"] == true;
        let problem = string(&self.rules, "problem");
        let control = self.rules["control"] == true && !paused && problem.is_empty();
        let mut body = col();
        if !problem.is_empty() {
            body = body.child(note(problem.to_owned(), p).text_color(p.danger))
        } else if paused {
            body = body.child(
                note(
                    t(
                        "监控服务未运行，已启用的规则已暂停。",
                        "The monitoring service is offline. Enabled rules are paused.",
                    ),
                    p,
                )
                .text_color(p.warning),
            )
        } else if self.rules["control"] == false {
            body = body.child(note(
                t(
                    "监控由另一个青屿窗口管理。",
                    "Another FileSkiff window manages folder monitoring.",
                ),
                p,
            ))
        } else if self.rules.is_null() {
            body = body.child(note(t("正在读取规则…", "Loading rules…"), p))
        }
        let mut tools = line().child(button("refresh", t("刷新", "Refresh"), p, false).on_click(
            cx.listener(|s, _, w, cx| {
                s.submit(Op::Monitor, json!({"action":"status"}), false, w, cx)
            }),
        ));
        if paused {
            tools = tools.child(
                action("resume", t("恢复监控", "Resume monitoring"), p, true).on_click(
                    cx.listener(|s, _, w, cx| {
                        s.submit(Op::Monitor, json!({"action":"resume"}), false, w, cx)
                    }),
                ),
            )
        }
        if control {
            if self.page == Page::History
                && self.activity_filter == 0
                && !array(&self.rules, "events").is_empty()
            {
                let confirmed = self.prompt.as_deref() == Some("clear");
                tools = tools.child(
                    button(
                        "clear",
                        if confirmed {
                            t("确认清空", "Confirm clear")
                        } else {
                            t("清空记录", "Clear log")
                        },
                        p,
                        confirmed,
                    )
                    .when(confirmed, |d| d.text_color(p.danger))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if confirmed {
                            s.submit(Op::Monitor, json!({"action":"clear"}), false, w, cx)
                        } else {
                            s.prompt = Some("clear".into());
                            cx.notify()
                        }
                    })),
                );
            }
            tools = tools.child(
                action("add", t("添加文件夹", "Add folder"), p, true)
                    .on_click(cx.listener(|s, _, w, cx| s.edit_rule(None, w, cx))),
            )
        }
        if self.page == Page::History {
            return (self.monitor_history(body, p, cx), tools);
        }
        if rules.is_empty() && !self.rules.is_null() {
            body = body.child(
                card(p)
                    .child(caption(t("暂未添加监控规则", "No monitoring rules yet.")))
                    .child(note(self.folder.clone(), p)),
            )
        }
        for (index, rule) in rules.iter().enumerate() {
            let folder = string(rule, "folder");
            let editing = rule.clone();
            let mut toggle = rule.clone();
            let enabled = rule["enabled"] == true;
            toggle["enabled"] = (!enabled).into();
            toggle["action"] = "save".into();
            if rule["ruleId"].is_string() {
                toggle["expectedRuleId"] = rule["ruleId"].clone();
                toggle["setEnabledOnly"] = true.into();
            }
            let key = string(rule, "key").to_string();
            let mut remove = json!({"action":"remove","key":key});
            if rule["ruleId"].is_string() {
                remove["expectedRuleId"] = rule["ruleId"].clone();
            }
            let confirmed = self.prompt.as_ref() == Some(&key);
            let mut actions = line()
                .child(
                    note(string(rule, "state").to_string(), p).text_color(if enabled {
                        p.active
                    } else {
                        p.dim
                    }),
                )
                .child(div().flex_1());
            if control {
                actions = actions
                    .child(
                        button(("edit", index), t("编辑", "Edit"), p, false).on_click(cx.listener(
                            move |s, _, w, cx| s.edit_rule(Some(editing.clone()), w, cx),
                        )),
                    )
                    .child(
                        button(
                            ("toggle", index),
                            if enabled {
                                t("暂停", "Pause")
                            } else {
                                t("启用", "Enable")
                            },
                            p,
                            false,
                        )
                        .on_click(cx.listener(move |s, _, w, cx| {
                            s.submit(Op::Monitor, toggle.clone(), false, w, cx)
                        })),
                    )
                    .child(
                        button(
                            ("remove", index),
                            if confirmed {
                                t("确认移除", "Confirm removal")
                            } else {
                                t("移除规则", "Remove rule")
                            },
                            p,
                            false,
                        )
                        .text_color(p.danger)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if confirmed {
                                s.submit(Op::Monitor, remove.clone(), false, w, cx)
                            } else {
                                s.prompt = Some(key.clone());
                                cx.notify()
                            }
                        })),
                    );
            }
            body = body.child(
                card(p)
                    .when(folder.eq_ignore_ascii_case(&self.folder), |c| {
                        c.border_color(p.active)
                    })
                    .child(
                        caption(folder.to_string())
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(note(detail(rule), p))
                    .child(actions),
            );
        }
        (body, tools)
    }
}

#[cfg(test)]
mod location_tests {
    use super::locate_change;
    use std::{fs, path::Path};

    #[test]
    fn locate_files_and_directories_without_running_them() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let parent = root.join("演示");
        fs::create_dir(&parent).unwrap();
        let file = parent.join("更新 01.exe");
        fs::write(&file, b"not a program").unwrap();
        assert_eq!(
            locate_change(&file, root, false),
            Some((file.as_path(), true))
        );
        assert_eq!(
            locate_change(&parent, root, false),
            Some((parent.as_path(), true))
        );
        // A new object could have been created with a previously deleted name.
        assert_eq!(
            locate_change(&file, root, true),
            Some((parent.as_path(), false))
        );
        assert_eq!(
            locate_change(&parent.join(r"已删除\旧.txt"), root, false),
            Some((parent.as_path(), false))
        );
        assert_eq!(locate_change(Path::new("relative"), root, false), None);
    }
}
