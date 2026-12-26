//! Operating-system changes and current-window index status have different owners.
//! Opening the page must not create an index, start a scan, or elevate.
use super::{
    super::settings::{card, note},
    pages::{row, separator},
    *,
};
use gpui_component::button::Button;

fn can_change(info: &Value, enable: bool) -> bool {
    info["owner"] == true
        && info["enabled"].is_boolean()
        && info["installed"].is_boolean()
        && if enable {
            info["available"] == true
                && (info["enabled"] == false
                    || info["running"] == false
                    || info["compatible"] == false)
        } else {
            info["enabled"] == true || info["installed"] == true
        }
}

fn can_recheck(index: &Value) -> bool {
    index["building"] == false && index["passive"] == false && index["error"].is_null()
}

fn changed() -> String {
    t(
        "系统设置已变化，请刷新状态后重试。",
        "System settings changed. Refresh the status and try again.",
    )
    .into()
}

impl Services {
    pub(super) fn index_status(&self) -> Result<Value, String> {
        let Some(index) = self.index.upgrade() else {
            return Ok(Value::Null);
        };
        match index.get() {
            Some(active) => active.request(&json!({"action":"status"})),
            None => Ok(Value::Null),
        }
    }

    pub(super) fn recheck(&self) -> Result<(), String> {
        let index = self.index.upgrade().ok_or_else(changed)?;
        let active = index.get().ok_or_else(changed)?;
        if !can_recheck(&active.request(&json!({"action":"status"}))?) {
            return Err(changed());
        }
        active.request(&json!({"action":"rebuild"}))?;
        Ok(())
    }

    pub(super) fn set_enhanced(&self, enable: bool, previous: &Value) -> Result<(), String> {
        let current = crate::enhanced::status()?;
        if !can_change(&current, enable)
            || ["owner", "installed", "enabled", "compatible", "running"]
                .iter()
                .any(|key| current[*key] != previous[*key])
        {
            return Err(changed());
        }
        crate::enhanced::set(enable, self.hwnd)
    }
}

fn drive_names(values: &Value, method: Option<&str>) -> String {
    values
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|drive| match method {
            None => drive.as_str(),
            Some(kind) if drive["method"] == kind => drive["drive"].as_str(),
            _ => None,
        })
        .filter(|s| matches!(s.as_bytes(), [letter,b':'] if letter.is_ascii_alphabetic()))
        .take(26)
        .collect::<Vec<_>>()
        .join("  ")
}

fn service_label(info: &Value) -> &'static str {
    if info["owner"] == false {
        t("其他账户管理", "Managed by another account")
    } else if info["installed"] == false {
        t("未安装", "Not installed")
    } else if info["compatible"] == false {
        t("需要更新", "Update required")
    } else if info["running"] == true {
        t("运行中", "Running")
    } else {
        t("未运行", "Not running")
    }
}

impl SystemSettings {
    // Only follow a scan already in progress. The serial changes on navigation,
    // writes and manual refresh. No service polling or work after closing.
    pub(super) fn observe_index(&self, serial: u64, cx: &mut Context<Self>) {
        let services = self.services.clone();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let current = |s: &Self| s.serial == serial && s.page == Section::Indexing;
                if !weak.read_with(cx, |s, _| current(s)).unwrap_or(false) {
                    break;
                }
                let api = services.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move { api.index_status() })
                    .await;
                if !weak
                    .update(cx, |s, cx| {
                        if !current(s) {
                            return false;
                        }
                        match result {
                            Ok(value) => s.state.index = value,
                            Err(message) => {
                                s.state.index = Value::Null;
                                s.state.issues.push(message);
                            }
                        }
                        cx.notify();
                        s.state.index["building"] == true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn index_action(
        &self,
        id: &'static str,
        label: &'static str,
        available: bool,
        edit: Change,
        cx: &mut Context<Self>,
    ) -> Button {
        let enabled = self.can_edit() && available;
        Button::new(id)
            .label(label)
            .outline()
            .disabled(!enabled)
            .on_click(cx.listener(move |s, _, _, cx| {
                if enabled && s.page == Section::Indexing {
                    s.run(Some(edit.clone()), cx);
                }
            }))
    }

    pub(super) fn indexing(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let info = &self.state.enhanced;
        let index = &self.state.index;
        let mut body = div().flex().flex_col().gap_3().min_w_0();
        if info.is_object() {
            let enhanced = info["enabled"] == true;
            let change = |enable| Change::Enhanced {
                enable,
                previous: info.clone(),
            };
            let name = t("增强索引", "Enhanced indexing");
            let hint = t(
                "标准模式可直接并行读取目录。开启增强索引后，青屿还会通过服务读取 NTFS 主文件表（MFT），安排扫描顺序。",
                "Standard indexing can read folders in parallel without a service. Enhanced indexing also uses the NTFS master file table (MFT) to plan scans.",
            );
            let mut panel = card(p)
                .child(row(
                    name,
                    hint,
                    "",
                    self.switch(
                        "enhanced-index",
                        name,
                        enhanced,
                        can_change(info, !enhanced),
                        change(!enhanced),
                        p,
                        cx,
                    ),
                    p,
                ))
                .child(separator(p));
            let service_hint = if info["owner"] == false {
                t(
                    "仅安装服务的账户可更改此设置。",
                    "Only the account that installed the service can change this setting.",
                )
            } else if info["available"] == false && !enhanced {
                t(
                    "此电脑没有可用于增强索引的本地 NTFS 磁盘。",
                    "No local NTFS drives are available for enhanced indexing.",
                )
            } else {
                t(
                    "开启时安装，关闭时移除。两项操作都需要 Windows 管理员授权。",
                    "Turning this on installs the service. Turning it off removes it. Both actions require Windows administrator approval.",
                )
            };
            panel = panel.child(row(
                t("青屿索引服务", "FileSkiff Index Service"),
                service_hint,
                "",
                div().text_color(p.dim).child(service_label(info)),
                p,
            ));
            let repair = enhanced && can_change(info, true);
            let remove = !enhanced && can_change(info, false);
            if repair || remove {
                let label = if remove {
                    t("移除服务…", "Remove service…")
                } else if info["compatible"] == false {
                    t("更新服务…", "Update service…")
                } else {
                    t("修复服务…", "Repair service…")
                };
                panel = panel.child(div().flex().justify_end().pb_3().child(self.index_action(
                    "index-repair",
                    label,
                    true,
                    change(repair),
                    cx,
                )));
            }
            let drives = drive_names(&info["drives"], None);
            if !drives.is_empty() {
                panel = panel.child(separator(p)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_3()
                        .child(t("支持增强索引的磁盘", "Eligible drives"))
                        .child(div().text_color(p.dim).child(drives)),
                );
            }
            body = body.child(panel);
        } else if self.loading {
            return body;
        }

        let status = index["status"].as_str().unwrap_or_else(|| {
            t(
                "打开全盘搜索后，可在这里查看索引进度。",
                "Open Search to view indexing progress here.",
            )
        });
        let mut status_card = card(p).child(row(
            t("索引状态", "Index status"),
            status,
            "",
            if index.is_object() {
                self.index_action(
                    "recheck-index",
                    t("重新核对本机索引", "Recheck local index"),
                    can_recheck(index),
                    Change::Recheck,
                    cx,
                )
                .into_any_element()
            } else {
                div().into_any_element()
            },
            p,
        ));
        let volumes = &index["enhanced"]["volumes"];
        for (method, label) in [
            ("mft", t("MFT 扫描", "MFT scan")),
            ("parallel", t("并行扫描", "Parallel scan")),
            ("standard", t("标准扫描", "Standard scan")),
        ] {
            let names = drive_names(volumes, Some(method));
            if !names.is_empty() {
                status_card = status_card.child(separator(p)).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .py_2()
                        .child(label)
                        .child(div().text_color(p.dim).child(names)),
                );
            }
        }
        let guidance = if index["passive"] == true {
            t(
                "索引由另一窗口维护，请在该窗口复查。",
                "Another window is managing the index. Recheck there.",
            )
        } else {
            t(
                "切换模式后保留已有索引，下次建库或重新核对时生效。",
                "Switching modes keeps your index. The new mode applies on the next build or recheck.",
            )
        };
        body.child(status_card.child(separator(p)).child(note(guidance,p).py_3()))
            .child(note(t(
                "两种模式都遵守 Windows 访问权限。点击全盘搜索中的「跳过目录」可单独复查遗漏。",
                "Both modes respect Windows permissions. Select Skipped folders in Search to recheck only those folders.",
            ),p))
    }
}

#[cfg(test)]
mod tests {
    use super::{can_change, can_recheck, drive_names, json};

    #[test]
    fn only_owner_can_repair_or_remove_an_existing_service() {
        let mut status = json!({"owner":false,"installed":true,"running":false,
            "compatible":false,"enabled":true,"available":true});
        assert!(!can_change(&status, true) && !can_change(&status, false));
        status["owner"] = true.into();
        assert!(can_change(&status, true) && can_change(&status, false));
        status["available"] = false.into();
        assert!(!can_change(&status, true) && can_change(&status, false));
    }

    #[test]
    fn default_mode_and_recheck_are_not_implicit_writes() {
        let status = json!({"owner":true,"installed":false,"enabled":false,"available":true});
        assert!(can_change(&status, true) && !can_change(&status, false));
        assert!(!can_change(&json!({}), true));
        assert!(!can_recheck(&json!({"passive":true,"building":false})));
        assert!(!can_recheck(&json!({"passive":false,"building":true})));
        assert!(can_recheck(&json!({"passive":false,"building":false})));
    }

    #[test]
    fn eligible_drives_are_separate_from_methods_actually_used() {
        let raw = json!(["C:", "D:", null, "wrong"]);
        assert_eq!(drive_names(&raw, None), "C:  D:");
        let volumes = json!([{"drive":"C:","method":"mft"},{"drive":"D:","method":"standard"}]);
        assert_eq!(drive_names(&volumes, Some("mft")), "C:");
        assert_eq!(drive_names(&volumes, Some("standard")), "D:");
    }
}
