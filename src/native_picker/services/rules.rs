use super::*;
use gpui_component::switch::Switch;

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
    if rule["notify"] == true {
        names.push(t("通知", "Notify"))
    }
    if !string(rule, "actionId").is_empty() {
        names.push("Quicker")
    }
    names.join(" · ")
}
impl Panel {
    fn edit_rule(&mut self, rule: Option<Value>, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.rule=rule.unwrap_or_else(||json!({"events":15,"enabled":true,"notify":true,"recursive":false,"folder":self.folder}));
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
        let body=col().child(caption(title)).child(self.destination(&self.rule_path,t("文件夹","Folder"),p,cx))
   .child(card(p).child(caption(t("记录事件","Events"))).child(checks)
      .child(self.rule_switch("recursive",t("包含子文件夹","Include subfolders"),p,cx))
      .child(self.rule_switch("notify",t("显示桌面通知","Show desktop notifications"),p,cx))
      .child(self.rule_switch("enabled",t("启用","Enable"),p,cx)))
   .child(input(&self.action_id,t("变化时运行 Quicker 动作（可选）","Run a Quicker action on changes (optional)"),p))
   .child(note(t("只填写已安装且信任的动作。匹配的变化会自动触发动作，事件以 JSON 分批传入。清空 ID 可取消联动，保留记录和通知设置。","Choose an installed action you trust. Matching events run it automatically in JSON batches. Clear the ID to keep only the log and your notification settings."),p));
        let actions = line()
            .child(
                button("back", t("取消", "Cancel"), p, false)
                    .on_click(cx.listener(|s, _, _, cx| s.change(Page::Rules, cx))),
            )
            .child(
                action("rule-save", t("保存规则", "Save rule"), p, true).on_click(cx.listener(
                    |s, _, w, cx| {
                        let mut args = s.rule.clone();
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
            return body.child(note(t("暂无变化记录", "No activity yet."), p));
        }
        let mut rows = card(p).gap_0().py_0();
        for (index, entry) in entries.iter().enumerate() {
            let kind = string(entry, "kind");
            let label = changes()
                .into_iter()
                .find_map(|(_, k, d)| (k == kind).then_some(d))
                .unwrap_or(t("状态", "Status"));
            let time = data::modified(entry["time"].as_i64());
            let path = string(entry, "path").to_owned();
            let old = string(entry, "oldPath");
            let mut info = col().gap_1().flex_1();
            if !old.is_empty() {
                info = info.child(note(old.to_string(), p).truncate())
            }
            if !path.is_empty() {
                info = info.child(div().truncate().child(path.clone()))
            }
            if !string(entry, "note").is_empty() {
                info = info.child(note(string(entry, "note").to_owned(), p))
            }
            let mut row = line()
                .py_2()
                .when(index > 0, |d| d.border_t_1().border_color(p.divider))
                .child(
                    col()
                        .gap_1()
                        .w(px(143.))
                        .child(caption(label).text_color(p.ink))
                        .child(note(time, p)),
                )
                .child(info);
            if !path.is_empty() {
                let folder = string(entry, "folder").to_string();
                row = row
                    .child(
                        button(("event-copy", index), t("复制路径", "Copy path"), p, false)
                            .on_click(cx.listener({
                                let copy = path.clone();
                                move |s, _, _, cx| s.copy(copy.clone(), cx)
                            })),
                    )
                    .child(
                        button(("event-open", index), t("定位", "Locate"), p, false).on_click(
                            cx.listener(move |s, _, _, cx| {
                                let target = path.clone();
                                let root = folder.clone();
                                let roots = s.session.roots.clone();
                                let work = cx.background_executor().spawn(async move {
                                    let location = Path::new(&target)
                                        .parent()
                                        .filter(|d| d.is_dir())
                                        .unwrap_or_else(|| Path::new(&root));
                                    spawn_window(&location.to_string_lossy(), &roots, true)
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
            rows = rows.child(row);
        }
        body = body.child(rows);
        body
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
        } else {
            body = body.child(
                line()
                    .child(
                        caption(format!(
                            "{} / {}",
                            self.rules["active"].as_u64().unwrap_or_default(),
                            rules.len()
                        ))
                        .text_color(p.active),
                    )
                    .child(note(
                        t(
                            "关闭窗口后继续监控，从托盘退出青屿时停止",
                            "Monitoring continues until you quit FileSkiff from the tray",
                        ),
                        p,
                    )),
            )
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
        if self.page == Page::History {
            if control && !array(&self.rules, "events").is_empty() {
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
            return (self.monitor_history(body, p, cx), tools);
        }
        if rules.is_empty() && !self.rules.is_null() {
            body = body.child(
                card(p)
                    .child(caption(t("暂未添加监控规则", "No monitoring rules yet.")))
                    .child(note(self.folder.clone(), p)),
            )
        }
        if control {
            tools = tools.child(
                action("add", t("添加文件夹", "Add folder"), p, true)
                    .on_click(cx.listener(|s, _, w, cx| s.edit_rule(None, w, cx))),
            )
        }
        for (index, rule) in rules.iter().enumerate() {
            let folder = string(rule, "folder");
            let editing = rule.clone();
            let mut toggle = rule.clone();
            let enabled = rule["enabled"] == true;
            toggle["enabled"] = (!enabled).into();
            toggle["action"] = "save".into();
            let key = string(rule, "key").to_string();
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
                                s.submit(
                                    Op::Monitor,
                                    json!({"action":"remove","key":key}),
                                    false,
                                    w,
                                    cx,
                                )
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
