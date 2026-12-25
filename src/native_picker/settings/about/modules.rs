//! The settings UI owns this entity only while About is selected. Its
//! foreground task holds a weak reference, so leaving the page cancels
//! sampling even if the settings panel and update tasks stay alive.
use super::{Palette, card, glyph, title};
use crate::{
    i18n::t,
    module_status::{self, Snapshot},
};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use std::time::Duration;

pub(super) struct ModuleCard {
    dark: bool,
    sample: Option<Result<Snapshot, String>>,
    _sampler: Task<()>,
}

impl ModuleCard {
    pub(super) fn new(dark: bool, cx: &mut Context<Self>) -> Self {
        let sampler = cx.spawn(async move |this, cx| {
            loop {
                let result = cx
                    .background_executor()
                    .spawn(async { module_status::snapshot() })
                    .await;
                if this
                    .update(cx, |s, cx| {
                        if s.sample.as_ref() != Some(&result) {
                            s.sample = Some(result);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        });
        Self {
            dark,
            sample: None,
            _sampler: sampler,
        }
    }
}

// Match the binary units used by Task Manager and the rest of the browser.
fn memory(bytes: Option<u64>) -> String {
    match bytes {
        None => t("暂不可用", "Unavailable").to_owned(),
        Some(n) if n > 0 && n < 1_048_576 / 10 => "< 0.1 MB".to_owned(),
        Some(n) => format!("{:.1} MB", n as f64 / 1_048_576.),
    }
}

fn total(sample: &Snapshot) -> Option<u64> {
    if sample.modules.iter().any(|m| m.unverified) {
        return None;
    }
    sample
        .modules
        .iter()
        .filter(|m| !m.pids.is_empty())
        .try_fold(0u64, |sum, m| sum.checked_add(m.private_bytes?))
}

impl Render for ModuleCard {
    fn render(&mut self, w: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .child(title(t("模块状态", "Module status"), p)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .child(t("私有工作集", "Private working set")),
            );
        let mut panel = card(p).gap_0().py_2().child(heading.h(px(32.)));
        let sample = match &self.sample {
            Some(Ok(snapshot)) => snapshot,
            other => {
                // Keep the panel height stable during the first sample or a read error.
                let error = other.as_ref().and_then(|s| s.as_ref().err()).cloned();
                return panel.child(
                    div()
                        .id("modules-loading")
                        .h(px(124.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if error.is_some() {
                            t("暂不可用", "Unavailable")
                        } else {
                            t("加载中…", "Loading…")
                        })
                        .when_some(error, |d, message| {
                            d.tooltip(move |w, cx| Tooltip::new(message.clone()).build(w, cx))
                        }),
                );
            }
        };
        let labels = [
            ("\u{e8b7}", t("文件管理器", "File manager")),
            ("\u{e7f4}", t("青屿桌面", "FileSkiff Desktop")),
            ("\u{e9d9}", t("后台服务", "Background service")),
        ];
        for (i, (module, (icon, label))) in sample.modules.iter().zip(labels).enumerate() {
            let running = !module.pids.is_empty();
            let color = if running { p.active } else { p.dim };
            let name = if module.pids.len() > 1 {
                format!("{label} ({})", module.pids.len())
            } else {
                label.to_owned()
            };
            let mut row = div()
                .id(("about-module", i))
                .h(px(30.))
                .flex()
                .items_center()
                .gap_2()
                .rounded_md()
                .hover(move |d| d.bg(p.over))
                .child(glyph(icon).text_color(p.subtle))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.ink)
                        .child(name),
                )
                .when(w.viewport_size().width >= px(840.), |row| {
                    row.child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.dim)
                            .flex_none()
                            .w(px(90.))
                            .truncate()
                            .child(match module.pids.as_slice() {
                                [pid] => format!("PID {pid}"),
                                [pid, ..] => format!("PID {pid}…"),
                                _ => String::new(),
                            }),
                    )
                })
                .child(
                    div()
                        .w(px(104.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().size(px(6.)).rounded_full().bg(color))
                        .text_size(px(12.))
                        .child(if running {
                            t("运行中", "Running")
                        } else if module.unverified {
                            t("暂不可用", "Unavailable")
                        } else {
                            t("未运行", "Not running")
                        }),
                )
                .child(
                    div()
                        .w(px(99.))
                        .flex_none()
                        .text_right()
                        .text_color(if running { p.ink } else { p.dim })
                        .child(if running {
                            memory(module.private_bytes)
                        } else {
                            "—".to_owned()
                        }),
                );
            if running {
                let ids = module
                    .pids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let hint = format!("{label}   ·   PID {ids}");
                row = row.tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx));
            }
            panel = panel.child(row);
        }
        panel.child(
            div()
                .mt_1()
                .h(px(30.))
                .border_t_1()
                .border_color(p.divider)
                .flex()
                .items_center()
                .justify_between()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(t("合计", "Total"))
                .child(div().text_color(p.active).child(memory(total(sample)))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Snapshot, memory, total};

    #[test]
    fn only_running_modules_contribute_and_unknown_readings_do_not_become_zero() {
        let mut state = Snapshot::default();
        state.modules[0].pids = vec![41, 42];
        state.modules[0].private_bytes = Some(3 * 1_048_576);
        state.modules[2].pids.push(43);
        assert_eq!(total(&state), None);
        state.modules[2].private_bytes = Some(1_048_576 / 2);
        assert_eq!(total(&state), Some(3 * 1_048_576 + 1_048_576 / 2));
        assert_eq!(memory(total(&state)), "3.5 MB");
        state.modules[0].pids.clear();
        assert_eq!(total(&state), Some(1_048_576 / 2));
        state.modules[1].unverified = true;
        assert_eq!(total(&state), None);
    }
}
