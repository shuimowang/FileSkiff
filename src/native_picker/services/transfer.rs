use super::*;
fn outgoing(rows: &[Row], link: bool) -> Result<Value, String> {
    let limit = if link { 32 } else { 128 };
    if rows.is_empty() || rows.len() > limit {
        return Err(
            crate::i18n::fmt!("每批最多发送 {limit} 个文件。","Send at most {limit} files at a time.";limit),
        );
    }
    if rows.iter().any(|r| r.dir) {
        return Err(t(
            "请先压缩文件夹，或将其从清单移除。",
            "Compress folders first or remove them from the list.",
        )
        .into());
    }
    if link
        && rows
            .iter()
            .any(|r| r.bytes > 256 * 1024 * 1024 || r.name.encode_utf16().count() > 120)
    {
        return Err(t(
            "请移除不符合要求的文件。",
            "Remove the files marked in the list.",
        )
        .into());
    }
    let mut args = json!({"paths":rows.iter().map(|r|&r.path).collect::<Vec<_>>()});
    if let Some((_, revision)) = rows.iter().find_map(|r| r.shelf) {
        let ids = rows
            .iter()
            .filter_map(|r| r.shelf.filter(|(_, v)| *v == revision).map(|(id, _)| id))
            .collect::<Vec<_>>();
        if ids.len() != rows.len() {
            return Err(t(
                "暂存清单已变化，请重新选择。",
                "The shelf changed. Select the files again.",
            )
            .into());
        }
        args["shelf"] = json!({"revision":revision,"ids":ids})
    }
    Ok(args)
}
fn remaining(deadline: &Value) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let seconds = deadline
        .as_u64()
        .unwrap_or_default()
        .saturating_sub(now)
        .div_ceil(1000);
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
impl Panel {
    pub(super) fn in_progress(&self) -> bool {
        matches!(
            string(&self.status, "phase"),
            "waiting" | "connecting" | "confirm" | "awaiting" | "transferring"
        )
    }
    pub(super) fn outgoing(&self, link: bool) -> Result<Value, String> {
        outgoing(&self.files, link)
    }
    pub(super) fn files_view(&self, p: Palette, link: bool, cx: &mut Context<Self>) -> Div {
        if self.files.is_empty() {
            return card(p).child(note(
                t(
                    "请在文件列表中选中要发送的文件，再打开「局域网互传」。",
                    "Select files in the file list, then reopen LAN transfer.",
                ),
                p,
            ));
        }
        let total = self
            .files
            .iter()
            .fold(0u64, |n, f| n.saturating_add(f.bytes));
        let count = self.files.len();
        let mut body = card(p).gap_1().child(caption(format!(
            "{}   {}  ·  {}",
            t("文件清单", "Files"),
            count,
            bytes(total)
        )));
        if count > 128 {
            body = body.child(
                note(
                    t(
                        "每批请选择 1 至 128 个文件。",
                        "Select 1 to 128 files per batch.",
                    ),
                    p,
                )
                .text_color(p.danger),
            );
            return body;
        }
        for (index, file) in self.files.iter().enumerate() {
            let problem = if file.dir {
                t("请先压缩文件夹", "Compress the folder first")
            } else if link && file.bytes > 256 * 1024 * 1024 {
                t("超过 256 MiB", "Over 256 MiB")
            } else if link && file.name.encode_utf16().count() > 120 {
                t("文件名过长", "Name too long")
            } else {
                ""
            };
            let name = if file.shelf.is_some()
                && self
                    .files
                    .iter()
                    .filter(|r| r.name.eq_ignore_ascii_case(&file.name))
                    .count()
                    > 1
            {
                file.path.clone()
            } else {
                file.name.clone()
            };
            body = body.child(
                line()
                    .child(glyph(if file.dir { "\u{e8b7}" } else { "\u{e7c3}" }).text_color(p.dim))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(note(bytes(file.bytes), p).flex_none().text_right())
                    .when(!problem.is_empty(), |d| {
                        d.child(note(problem, p).text_color(p.danger))
                    })
                    .child(
                        button(("draft", index), "×", p, false).on_click(cx.listener(
                            move |s, _, _, cx| {
                                if !s.pending && index < s.files.len() {
                                    s.files.remove(index);
                                    s.error.clear();
                                    cx.notify()
                                }
                            },
                        )),
                    ),
            );
        }
        body
    }
    pub(super) fn lan_view(&self, p: Palette, cx: &mut Context<Self>) -> (Div, Div) {
        if self.page == Page::Receive {
            let body=col().child(self.destination(&self.path,t("保存到","Save to"),p,cx))
        .child(card(p).child(caption(t("接收码有效期 3 分钟。","The code is valid for 3 minutes."))).child(note(t("开启后，将接收地址和六位码告诉发送方。你确认文件清单后才会接收。","Share the address and six-digit code with the sender. Review the file list before accepting."),p)));
            let tools = line().child(
                action("receive", t("开启接收", "Start receiving"), p, true).on_click(cx.listener(
                    |s, _, w, cx| {
                        s.submit(
                            Op::Lan,
                            json!({"action":"receive","folder":value(&s.path,cx)}),
                            false,
                            w,
                            cx,
                        )
                    },
                )),
            );
            return (body, tools);
        }
        let mut body = col().child(
            line()
                .child(input(&self.address, t("接收地址", "Receiver address"), p))
                .child(input(&self.pin, t("接收码", "Receive code"), p))
                .child(
                    button(
                        "lan-discover",
                        t("附近的接收端", "Nearby receivers"),
                        p,
                        false,
                    )
                    .on_click(cx.listener(|s, _, w, cx| {
                        s.submit(Op::Nearby, json!({"action":"discover"}), false, w, cx)
                    })),
                ),
        );
        if let Some(peers) = self.peers.as_array() {
            let mut devices = line().flex_wrap();
            for (i, peer) in peers.iter().enumerate() {
                let target = string(peer, "address").to_string();
                devices = devices.child(
                    button(
                        ("peer", i),
                        format!("{}   {}", string(peer, "name"), target),
                        p,
                        false,
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        set(&s.address, &target, w, cx);
                        s.pin.update(cx, |v, cx| v.focus(w, cx))
                    })),
                );
            }
            if peers.is_empty() {
                devices = devices.child(note(
                    t(
                        "未发现接收端，可手动输入对方显示的地址。",
                        "No receivers found. Enter the address shown on the other PC.",
                    ),
                    p,
                ))
            }
            body = body.child(devices)
        }
        body = body.child(self.files_view(p, false, cx));
        let tools = if self.files.is_empty() {
            line().child(
                action("return-files", t("返回选择", "Back to files"), p, true)
                    .on_click(cx.listener(|s, _, _, cx| s.close(cx))),
            )
        } else {
            line().child(
                action("send", t("发送请求", "Request transfer"), p, true).on_click(cx.listener(
                    |s, _, w, cx| {
                        let mut args = match s.outgoing(false) {
                            Ok(a) => a,
                            Err(e) => return s.fail(e, cx),
                        };
                        args["action"] = "send".into();
                        args["address"] = value(&s.address, cx).into();
                        args["code"] = value(&s.pin, cx).into();
                        s.submit(Op::Lan, args, false, w, cx)
                    },
                )),
            )
        };
        (body, tools)
    }
    fn operation(
        &self,
        cmd: &'static str,
        label: &'static str,
        primary: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = self.status["id"].clone();
        action(cmd, label, p, primary).on_click(cx.listener(move |s, _, w, cx| {
            s.submit(Op::Lan, json!({"action":cmd,"id":id}), false, w, cx)
        }))
    }
    pub(super) fn progress(&self, p: Palette, cx: &mut Context<Self>) -> (Div, Div) {
        let snap = &self.status;
        let phase = string(snap, "phase");
        let incoming = snap["role"] == "receive";
        let title = match phase {
            "waiting" => t("等待发送方连接", "Waiting for sender"),
            "confirm" => t("确认接收文件", "Review incoming files"),
            "connecting" => t("正在连接…", "Connecting…"),
            "awaiting" => t("等待对方确认", "Waiting for approval"),
            "transferring" if incoming => t("正在接收", "Receiving"),
            "transferring" => t("正在发送", "Sending"),
            "done" if incoming => t("接收完成", "Received"),
            "done" => t("发送完成", "Sent"),
            "cancelled" => t("传输已取消", "Transfer cancelled"),
            _ => t("传输失败", "Transfer failed"),
        };
        let mut header = line()
            .child(
                caption(title)
                    .text_size(px(16.))
                    .line_height(px(23.))
                    .text_color(if phase == "error" { p.danger } else { p.ink }),
            )
            .child(
                note(string(snap, "peer").to_string(), p)
                    .truncate()
                    .flex_1(),
            );
        if snap["expiresAt"].as_u64().unwrap_or(0) > 0 {
            header = header.child(caption(remaining(&snap["expiresAt"])))
        }
        let mut body = col().child(header);
        if incoming {
            body = body.child(note(string(snap, "folder").to_string(), p).truncate())
        }
        if phase == "waiting" {
            let code = string(snap, "code").to_owned();
            let mut invite = card(p).child(
                line()
                    .child(note(t("接收码", "Receive code"), p))
                    .child(
                        caption(code.clone())
                            .text_size(px(29.))
                            .line_height(px(35.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.active),
                    )
                    .child(
                        button("pin", t("复制", "Copy"), p, false)
                            .on_click(cx.listener(move |s, _, _, cx| s.copy(code.clone(), cx))),
                    ),
            );
            for (i, addr) in array(snap, "addresses")
                .iter()
                .filter_map(Value::as_str)
                .enumerate()
            {
                let addr = addr.to_string();
                invite = invite.child(
                    line()
                        .child(note(t("接收地址", "Receiver address"), p))
                        .child(caption(addr.clone()))
                        .child(
                            button(("receiver", i), t("复制", "Copy"), p, false)
                                .on_click(cx.listener(move |s, _, _, cx| s.copy(addr.clone(), cx))),
                        ),
                );
            }
            body = body.child(invite)
        }
        let items = array(snap, "files");
        if !items.is_empty() {
            let sum = |key: &str| {
                items.iter().fold(0u64, |a, f| {
                    a.saturating_add(f[key].as_u64().unwrap_or_default())
                })
            };
            let (total, done) = (sum("size"), sum("done"));
            let fraction = if total > 0 {
                (done as f64 / total as f64).min(1.) as f32
            } else if phase == "done" {
                1.
            } else {
                0.
            };
            let mut list = card(p)
                .child(caption(format!(
                    "{}   {}     {} / {}",
                    t("文件清单", "Files"),
                    items.len(),
                    bytes(done),
                    bytes(total)
                )))
                .child(
                    div().w_full().h(px(5.)).rounded_full().bg(p.divider).child(
                        div()
                            .w(relative(fraction))
                            .h_full()
                            .rounded_full()
                            .bg(p.active),
                    ),
                );
            for item in items {
                let saved = string(item, "savedName");
                let name = if saved.is_empty() {
                    string(item, "name")
                } else {
                    saved
                };
                let state = if item["saved"] == true {
                    t("已保存", "Saved").to_string()
                } else if phase == "transferring" {
                    bytes(item["done"].as_u64().unwrap_or_default())
                } else {
                    String::new()
                };
                list = list.child(
                    line()
                        .child(div().min_w_0().flex_1().truncate().child(name.to_string()))
                        .child(
                            note(bytes(item["size"].as_u64().unwrap_or_default()), p)
                                .text_right()
                                .w(px(92.))
                                .flex_none(),
                        )
                        .child(
                            note(state, p)
                                .text_color(p.active)
                                .w(px(92.))
                                .text_right()
                                .flex_none(),
                        ),
                );
            }
            body = body.child(list)
        }
        let mut tools = line();
        if phase == "confirm" {
            body = body.child(note(
                t(
                    "请核对发送方和文件清单。",
                    "Check the sender and files before accepting.",
                ),
                p,
            ));
            tools = tools
                .child(self.operation("reject", t("拒绝", "Decline"), false, p, cx))
                .child(self.operation("accept", t("接收", "Accept"), true, p, cx))
        } else if self.in_progress() {
            body = body.child(note(
                t(
                    "关闭面板后传输仍会继续。",
                    "Transfers continue when this panel is closed.",
                ),
                p,
            ));
            tools = tools.child(self.operation(
                "cancel",
                t("取消传输", "Cancel transfer"),
                false,
                p,
                cx,
            ))
        } else {
            let message = string(snap, "message");
            if !message.is_empty() {
                body = body.child(
                    note(message.to_string(), p).text_color(if phase == "error" {
                        p.danger
                    } else {
                        p.dim
                    }),
                )
            }
            if incoming && items.iter().any(|v| v["saved"] == true) {
                tools = tools.child(
                    button(
                        "received-folder",
                        t("打开接收目录", "Open folder"),
                        p,
                        false,
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        if let Err(e) =
                            spawn_window(string(&s.status, "folder"), &s.session.roots, true)
                        {
                            s.fail(e, cx)
                        }
                    })),
                )
            }
            tools = tools.child(self.operation("reset", t("新传输", "New transfer"), true, p, cx))
        }
        (body, tools)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::core::prelude::v1::test;
    #[test]
    fn shelf_selection_stays_bound_to_the_displayed_revision() {
        let mut a = Row::folder("A".into());
        a.dir = false;
        a.shelf = Some((9, 12));
        let mut b = a.clone();
        b.shelf = Some((11, 12));
        b.path = "B".into();
        let body = outgoing(&[a.clone(), b.clone()], false).unwrap();
        assert_eq!(
            body,
            json!({"shelf":{"revision":12,"ids":[9,11]},"paths":["A","B"]})
        );
        b.shelf = Some((11, 15));
        assert!(outgoing(&[a.clone(), b], false).is_err());
        a.bytes = (256 << 20) + 1;
        assert!(outgoing(&[a.clone()], true).is_err());
        assert!(outgoing(&[a], false).is_ok());
    }
}
