use super::*;

const DIRECTIONS: [&str; 2] = ["send", "receive"];
fn normalize_id(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(id) = crate::quicker::parse_action(value) {
        return Some(id);
    }
    let lower = value.to_ascii_lowercase();
    let tail = lower.strip_prefix("https://getquicker.net/")?;
    let (route, query) = tail.split_once('?')?;
    if route.trim_end_matches('/') != "sharedaction" {
        return None;
    }
    query.split(['&', '#']).find_map(|q| {
        q.strip_prefix("code=")
            .and_then(crate::quicker::parse_action)
    })
}
fn defaults(value: &Value, managed: bool) -> Value {
    let mut prefs = json!({});
    for direction in DIRECTIONS {
        let saved = &value[direction];
        let provider = match string(saved, "provider") {
            "custom" => "custom",
            "link" => "link",
            _ if managed && saved.is_null() => "link",
            _ => "off",
        };
        let format = match (direction, string(saved, "format")) {
            ("send", "json") => "json",
            ("send", _) => "paths",
            (_, "folder") => "folder",
            _ => "none",
        };
        let id = normalize_id(string(saved, "id")).unwrap_or_default();
        prefs[direction] = json!({"provider":provider,"format":format,"id":id})
    }
    prefs
}
pub(super) fn profiles(session: &Session, save: Option<Value>) -> Result<Value, String> {
    let path = session.storage.clone();
    let managed = std::env::current_exe().is_ok_and(|e| crate::update::managed_path(&e));
    let prefs = Preferences::new(path, true);
    let mut saved = favorites::load(&prefs, &session.roots)?;
    if let Some(value) = save {
        let data = defaults(&value, managed);
        if DIRECTIONS
            .iter()
            .any(|&k| data[k]["provider"] == "custom" && string(&data[k], "id").is_empty())
        {
            return Err(t(
                "请填写有效的动作 GUID 或 Quicker 分享链接。",
                "Enter a valid action GUID or Quicker share link.",
            )
            .into());
        }
        saved["initial"] = true.into();
        prefs.note(1, &saved);
        saved
            .as_object_mut()
            .ok_or(t("设置无法读取。", "Could not read settings."))?
            .remove("initial");
        saved["prefs"]["phone"] = data;
        prefs.save(2, &saved)?;
        saved = favorites::load(&prefs, &session.roots)?;
    }
    Ok(defaults(&saved["prefs"]["phone"], managed))
}
fn label(key: &str) -> &'static str {
    match key {
        "custom" => t("自定义 Quicker 动作", "Custom Quicker action"),
        "link" => "Quicker Link",
        "off" => t("关闭", "Off"),
        "send" => t("发送到手机", "Send to phone"),
        "receive" => t("从手机接收", "Receive from phone"),
        "json" => t("JSON 字符串数组", "JSON array of paths"),
        "paths" => t("完整路径，每行一个", "Full paths, one per line"),
        "none" => t("不传参数", "No parameter"),
        "folder" => t("当前目录的完整路径", "Current folder path"),
        _ => "",
    }
}
impl Panel {
    fn configure_phone(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.draft = self.routes.clone();
        for (index, k) in DIRECTIONS.iter().enumerate() {
            set(&self.phone_id[index], string(&self.draft[*k], "id"), w, cx)
        }
        self.change(Page::Setup, cx)
    }
    fn options(
        &self,
        index: usize,
        field: &'static str,
        keys: &[&'static str],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let k = DIRECTIONS[index];
        let mut choices = line().flex_wrap();
        for &key in keys {
            let current = self.draft[k][field] == key;
            choices = choices.child(button((key, index), label(key), p, current).on_click(
                cx.listener(move |s, _, _, cx| {
                    if !s.pending {
                        s.draft[k][field] = key.into();
                        cx.notify()
                    }
                }),
            ))
        }
        choices
    }
    fn phone_setup(&self, p: Palette, cx: &mut Context<Self>) -> (Div, Div) {
        let mut body=col().child(caption(Page::Setup.label()))
      .child(note(t("只绑定已安装且信任的 Quicker 动作。保存设置不会执行动作，点击收发按钮后才会运行。","Choose only installed Quicker actions you trust. Actions run when you click a transfer button."),p));
        for (i, key) in DIRECTIONS.into_iter().enumerate() {
            let mut group = card(p).child(caption(label(key))).child(self.options(
                i,
                "provider",
                &["off", "link", "custom"],
                p,
                cx,
            ));
            if self.draft[key]["provider"] == "custom" {
                let formats = if i == 0 {
                    ["paths", "json"]
                } else {
                    ["none", "folder"]
                };
                group = group
                    .child(input(
                        &self.phone_id[i],
                        t("动作 ID 或分享 ID", "Action ID or share ID"),
                        p,
                    ))
                    .child(self.options(i, "format", &formats, p, cx));
            } else if self.draft[key]["provider"] == "link" {
                group = group.child(note(
                    if i == 0 {
                        t(
                            "加入 Quicker Link 待发送列表，在那里确认发送。",
                            "Queue the files in Quicker Link for review before sending.",
                        )
                    } else {
                        t(
                            "打开 Quicker Link 配对页，查看或设置接收目录。",
                            "Open Quicker Link pairing to view or choose the save location.",
                        )
                    },
                    p,
                ))
            }
            body = body.child(group);
        }
        let tools = line()
            .child(
                button("phone-back", t("取消", "Cancel"), p, false)
                    .on_click(cx.listener(|s, _, _, cx| s.change(Page::Phone, cx))),
            )
            .child(
                action("phone-save", t("保存", "Save"), p, true).on_click(cx.listener(
                    |s, _, w, cx| {
                        let mut out = s.draft.clone();
                        for (i, k) in DIRECTIONS.into_iter().enumerate() {
                            out[k]["id"] = value(&s.phone_id[i], cx).into()
                        }
                        s.submit(Op::Save, out, false, w, cx)
                    },
                )),
            );
        (body, tools)
    }
    fn handoff(&mut self, dir: &str, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        let route = &self.routes[dir];
        let link = route["provider"] == "link";
        if !link && route["provider"] != "custom" {
            return;
        }
        let mut args = if dir == "send" {
            match self.outgoing(link) {
                Ok(v) => v,
                Err(e) => return self.fail(e, cx),
            }
        } else {
            json!({"paths":[]})
        };
        if link {
            args["action"] = "phone".into()
        } else {
            args["action"] = "custom".into();
            args["direction"] = dir.into();
            args["id"] = route["id"].clone();
            args["format"] = route["format"].clone();
            args["folder"] = if dir == "receive" && route["format"] == "folder" {
                self.session.path.clone().into()
            } else {
                "".into()
            };
        }
        self.submit(Op::Phone, args, false, w, cx)
    }
    pub(super) fn phone_view(&self, p: Palette, cx: &mut Context<Self>) -> (Div, Div) {
        if self.page == Page::Setup {
            return self.phone_setup(p, cx);
        }
        let mut body=col().child(note(t("手机互传为可选功能。电脑之间可直接传输。连接 Android 手机需使用 Quicker 和 Quicker Link，也可选择受信任的自定义 Quicker 动作。","Phone transfers are optional. PCs can transfer files directly. For Android, use Quicker with Quicker Link or choose a trusted custom Quicker action."),p));
        let mut tools = line();
        if self.routes.is_null() {
            if !self.pending {
                tools = tools.child(button("reload", t("重试", "Retry"), p, false).on_click(
                    cx.listener(|s, _, w, cx| s.submit(Op::Load, Value::Null, false, w, cx)),
                ))
            }
            return (body, tools);
        }
        body = body.child(
            line()
                .child(caption(t("手机互传", "Phone transfers")).font_weight(FontWeight::SEMIBOLD))
                .child(div().flex_1())
                .child(
                    button("phone-config", t("设置", "Settings"), p, false)
                        .on_click(cx.listener(|s, _, w, cx| s.configure_phone(w, cx))),
                ),
        );
        let mut configured = false;
        if DIRECTIONS
            .iter()
            .any(|&k| self.routes[k]["provider"] == "link")
        {
            tools = tools.child(
                button("phone-help", t("安装动作", "Get action"), p, false).on_click(cx.listener(
                    |s, _, w, cx| s.submit(Op::Phone, json!({"action":"phone_help"}), false, w, cx),
                )),
            );
        }
        for key in ["receive", "send"] {
            let route = &self.routes[key];
            let provider = string(route, "provider");
            if provider == "off" {
                continue;
            }
            configured = true;
            let send = key == "send";
            let mut row = card(p).child(
                line()
                    .child(caption(label(key)))
                    .child(note(label(provider), p)),
            );
            if provider == "custom" {
                row = row.child(note(
                    format!(
                        "{} · {}",
                        string(route, "id"),
                        label(string(route, "format"))
                    ),
                    p,
                ));
                if send {
                    let params = if route["format"] == "json" {
                        json!(
                            self.files
                                .iter()
                                .take(128)
                                .map(|r| &r.path)
                                .collect::<Vec<_>>()
                        )
                        .to_string()
                    } else {
                        self.files
                            .iter()
                            .take(128)
                            .map(|r| r.path.as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    row = row.child(note(params, p))
                } else if route["format"] == "folder" {
                    row = row.child(note(self.session.path.clone(), p))
                }
            } else if send {
                row=row.child(note(t("在 Quicker Link 中确认发送。所有已连接的手机都可接收，请先核对设备。","Confirm in Quicker Link after checking devices. Any connected phone can accept the offer."),p));
            } else {
                row=row.child(note(t("同一局域网内扫码配对。在 Android 分享菜单选择 Quicker Link 传回电脑，保存位置见配对页。","Pair on the same LAN. Choose Quicker Link in the Android share menu to send to this PC. The pairing screen shows the save location."),p));
            }
            body = body.child(row);
            if send {
                body = body.child(self.files_view(p, provider == "link", cx));
                if self.files.is_empty() {
                    continue;
                }
            }
            let button_label = match (send, provider) {
                (true, "custom") => t("运行发送动作", "Run send action"),
                (false, "custom") => t("运行接收动作", "Run receive action"),
                (false, _) => t("接收与配对", "Receive & pair"),
                _ => label(key),
            };
            tools = tools.child(
                action(key, button_label, p, send || self.files.is_empty())
                    .on_click(cx.listener(move |s, _, w, cx| s.handoff(key, w, cx))),
            );
        }
        if !configured {
            body = body.child(card(p).child(note(
                t(
                    "已关闭手机收发，可在设置中启用。",
                    "Phone transfers are off. Enable them in Settings.",
                ),
                p,
            )));
            tools = tools.child(
                action("configure", Page::Setup.label(), p, true)
                    .on_click(cx.listener(|s, _, w, cx| s.configure_phone(w, cx))),
            );
        }
        (body, tools)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn optional_routes_keep_separate_defaults_and_validate_share_urls() {
        let standalone = defaults(&Value::Null, false);
        assert_eq!(standalone["receive"]["provider"], "off");
        assert_eq!(standalone["send"]["provider"], "off");
        let linked = defaults(&json!({"send":{"provider":"off"}}), true);
        assert_eq!(linked["send"]["provider"], "off");
        assert_eq!(linked["receive"]["provider"], "link");
        let id = "8203df46-3205-4466-a393-944edd208461";
        assert_eq!(
            normalize_id(&format!("https://getquicker.net/Sharedaction?code={id}")).unwrap(),
            id
        );
        assert_eq!(
            normalize_id(&format!("https://example.com/Sharedaction?code={id}")),
            None
        );
    }
}
