//! Bounded index diagnostics. No filesystem calls on hover.
use super::{Browser, Page, Palette, Scope, glyph, location::drive, t};
use gpui::{prelude::*, *};
use gpui_component::tooltip::Tooltip;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

#[derive(Default, Deserialize, PartialEq)]
#[serde(default)]
struct Counts {
    denied: u64,
    busy: u64,
    other: u64,
    recovered: u64,
    wer: u64,
}

impl Counts {
    fn skipped(&self) -> u64 {
        // WER is a subset of denied. Successful retries are already indexed.
        self.denied + self.busy + self.other
    }

    fn reasons(&self) -> String {
        [
            (t("拒绝访问", "Access denied"), self.denied),
            (t("占用中", "In use"), self.busy),
            (t("其他", "Other"), self.other),
            (t("重试后恢复", "Recovered on retry"), self.recovered),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(label, n)| format!("{label} {n}"))
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

#[derive(Deserialize, PartialEq)]
struct Root {
    root: String,
    #[serde(default)]
    cached: bool,
    #[serde(flatten)]
    counts: Counts,
}

#[derive(Deserialize, PartialEq)]
struct Example {
    path: String,
    kind: String,
    code: Option<i32>,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Coverage {
    scope_issue: Option<String>,
    scope_skipped: Option<u64>,
    roots: Vec<Root>,
    examples: Vec<Example>,
    #[serde(flatten)]
    totals: Counts,
}

impl Coverage {
    pub(super) fn scope_note(&self) -> Option<&'static str> {
        Some(match self.scope_issue.as_deref()? {
            "denied" => t(
                "没有权限列出当前目录的内容。",
                "You don't have permission to list this folder.",
            ),
            _ => t(
                "暂时无法索引当前目录。",
                "This folder could not be indexed.",
            ),
        })
    }

    // Root counts describe a whole drive. Never present that number as a
    // count of missing folders beneath the currently selected directory.
    pub(super) fn skipped(&self, scope: &Scope) -> u64 {
        match scope {
            Scope::All => self.totals.skipped(),
            Scope::Folder => self
                .scope_skipped
                .unwrap_or_else(|| u64::from(self.scope_issue.is_some())),
            Scope::Drives(_) => self
                .roots
                .iter()
                .filter(|r| matches_scope(scope, &r.root))
                .map(|r| r.counts.skipped())
                .sum(),
        }
    }

    fn details(&self, scope: &Scope, path: &str, p: Palette, w: &Window) -> Div {
        let title = t("索引覆盖范围", "Index coverage");
        let mut card = div()
            .w((w.viewport_size().width - px(58.)).min(px(386.)))
            .flex()
            .flex_col()
            .gap_1()
            .py_2()
            .px_1()
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(p.dim)
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.ink)
                    .child(title),
            )
            .child(self.scope_note().unwrap_or_else(|| {
                t(
                    "无权访问的目录仅显示名称，占用中的目录可能仍显示旧结果。",
                    "Restricted folders show only their names. Busy folders may show older results.",
                )
            }));
        let roots = self.roots.iter().filter(|r| match scope {
            Scope::Folder => crate::index::within(Path::new(path), Path::new(&r.root)),
            _ => matches_scope(scope, &r.root),
        });
        for r in roots.take(6) {
            let mut name = r.root.clone();
            if r.cached {
                name.push_str(&format!(" · {}", t("上次扫描", "Last scan")));
            }
            card = card.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .max_w(px(120.))
                            .truncate()
                            .text_color(p.ink)
                            .child(name),
                    )
                    .child(div().flex_1().min_w_0().child(r.counts.reasons())),
            );
            if r.counts.wer > 0 {
                card = card.child(div().pl_3().child(format!(
                    "↳ {} {}",
                    t("Windows 错误报告", "Windows error reports"),
                    r.counts.wer
                )));
            }
        }
        let examples = self.examples.iter().filter(|x| match scope {
            Scope::Folder => {
                crate::index::within(Path::new(&x.path), Path::new(path))
                    || crate::index::within(Path::new(path), Path::new(&x.path))
            }
            _ => matches_scope(scope, &x.path),
        });
        for (i, example) in examples.take(3).enumerate() {
            if i == 0 {
                card = card.child(
                    div()
                        .mt_1()
                        .pt_1()
                        .border_t_1()
                        .border_color(p.divider)
                        .text_color(p.ink)
                        .child(t("示例", "Examples")),
                );
            }
            let label = match example.kind.as_str() {
                "denied" => t("拒绝访问", "Access denied"),
                "busy" => t("占用中", "In use"),
                _ => t("其他", "Other"),
            };
            let why = example
                .code
                .map_or_else(|| label.to_owned(), |n| format!("{label} ({n})"));
            card = card.child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(example_label(&example.path)),
                    )
                    .child(div().flex_none().child(why)),
            );
        }
        card
    }
}

// Keep the missing folder visible even for a deeply nested Windows path.
// Never modify the actual path used for matching or retrying.
fn example_label(path: &str) -> String {
    let width = |s: &str| {
        s.chars()
            .map(|ch| if ch.is_ascii() { 1 } else { 2 })
            .sum::<usize>()
    };
    if width(path) <= 34 {
        return path.to_owned();
    }
    let root = Path::new(path)
        .components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .filter(|s| s.len() == 2)
        .unwrap_or("");
    let tail = path.rsplit('\\').next().unwrap_or(path);
    let parent = Path::new(path)
        .parent()
        .and_then(Path::file_name)
        .and_then(|x| x.to_str());
    if let Some(parent) = parent
        && width(parent) + width(tail) <= 27
    {
        return format!(r"{root}\…\{parent}\{tail}");
    }
    if width(tail) <= 28 {
        return format!(r"{root}\…\{tail}");
    }
    let first = tail.chars().take(8).collect::<String>();
    let last = tail.chars().rev().take(6).collect::<Vec<_>>();
    format!(
        r"{root}\…\{first}…{}",
        last.into_iter().rev().collect::<String>()
    )
}

fn matches_scope(scope: &Scope, path: &str) -> bool {
    match scope {
        Scope::Drives(selected) => drive(path).is_some_and(|d| selected.contains(d)),
        _ => true,
    }
}

fn retry_request(scope: &Scope, path: &str) -> Value {
    let mut request = json!({"action": "retrySkipped"});
    scope.apply(&mut request, path);
    request
}

impl Browser {
    fn retry_blocked(&self) -> Option<&'static str> {
        if self.search.page.passive {
            Some(t(
                "索引由另一窗口维护，请在该窗口复查。",
                "Another window is managing the index. Recheck there.",
            ))
        } else if self.search.page.building {
            Some(t(
                "请等索引更新完成后再复查。",
                "Wait for indexing to finish before rechecking.",
            ))
        } else if !self.ready_for_refresh() || self.index.get().is_none() {
            Some(t(
                "请等当前操作完成后再复查。",
                "Wait for the current operation to finish before rechecking.",
            ))
        } else {
            None
        }
    }

    fn retry_skipped(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let scope = &self.search.query.scope;
        if self.source != "search"
            || self.retry_blocked().is_some()
            || self.search.page.coverage.skipped(scope) == 0
        {
            return;
        }
        let Some(index) = self.index.get() else {
            return;
        };
        // This call only queues the request. Keep rows, focus and selection.
        match index.request(&retry_request(scope, &self.session.path)) {
            Ok(state) => {
                self.search.page.update_diagnostics(Page::read(&state));
                self.follow_picker_coverage(w, cx);
            }
            Err(err) => self.error = err,
        }
        cx.notify();
    }

    // Browse mode already has a version-aware poll in results.rs. A picker
    // needs a short-lived observer only while its existing writer is busy.
    pub(in super::super) fn follow_picker_coverage(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.mode == super::super::Mode::Browse
            || !self.search.page.building
            || self.source != "search"
            || self.index.get().is_none()
        {
            return;
        }
        let ticket = self.generation;
        let mut status = json!({"action":"status"});
        self.search
            .query
            .scope
            .apply(&mut status, &self.session.path);
        cx.spawn_in(w, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(760))
                    .await;
                let keep = this
                    .update_in(cx, |s, w, cx| {
                        if s.generation != ticket || s.source != "search" || !s.search.page.building
                        {
                            return false;
                        }
                        if !s.ready_for_refresh() {
                            return true;
                        }
                        let Some(index) = s.index.get() else {
                            return false;
                        };
                        let state = match index.request(&status) {
                            Ok(value) => Page::read(&value),
                            Err(err) => {
                                s.search.page.building = false;
                                s.error = err;
                                cx.notify();
                                return false;
                            }
                        };
                        let page = &mut s.search.page;
                        if !state.building
                            && (state.version != page.version
                                || state.count_indexed != page.count_indexed)
                        {
                            s.refresh_preserving(w, cx);
                            return false;
                        }
                        if page.update_diagnostics(state) {
                            cx.notify();
                        }
                        page.building
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    pub(in super::super) fn coverage_badge(
        &self,
        p: Palette,
        compact: bool,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let coverage = &self.search.page.coverage;
        let scope = &self.search.query.scope;
        let n = coverage.skipped(scope);
        if n == 0 {
            return None;
        }
        let label = format!("{} {n}", t("跳过目录", "Skipped folders"));
        let coverage = coverage.clone();
        let scope = scope.clone();
        let path = self.session.path.clone();
        let blocked = self.retry_blocked();
        let hint = blocked.unwrap_or_else(|| {
            t(
                "点击仅复查当前搜索范围内已跳过的目录。",
                "Click to recheck only skipped folders in this search area.",
            )
        });
        let generation = self.generation;
        Some(
            div()
                .id("index-coverage")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .min_w(px(26.))
                .max_w(px(184.))
                .gap_1()
                .h(px(24.))
                .px_1()
                .rounded_md()
                .text_size(px(12.))
                .text_color(p.dim)
                .aria_label(format!("{label} · {hint}"))
                .child(glyph("\u{e946}").text_size(px(13.)))
                .when(!compact, |d| {
                    d.child(div().min_w_0().truncate().child(label))
                })
                .when(blocked.is_none(), |d| {
                    d.role(Role::Button)
                        .cursor_pointer()
                        .hover(move |d| d.bg(p.over).text_color(p.active))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            cx.stop_propagation();
                            if s.generation == generation {
                                s.retry_skipped(w, cx);
                            }
                        }))
                })
                .tooltip(move |w, cx| {
                    let (coverage, scope, path) = (coverage.clone(), scope.clone(), path.clone());
                    Tooltip::element(move |w, _| {
                        coverage.details(&scope, &path, p, w).child(
                            div()
                                .mt_1()
                                .pt_1()
                                .border_t_1()
                                .border_color(p.divider)
                                .when(blocked.is_none(), |d| d.text_color(p.active))
                                .child(hint),
                        )
                    })
                    .build(w, cx)
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Page, Scope, example_label, json, retry_request};

    #[test]
    fn long_examples_keep_the_folder_name_and_drive() {
        assert_eq!(example_label(r"C:\Windows\Temp"), r"C:\Windows\Temp");
        let deep = example_label(r"E:\QA\xxxxxxx\0000000000000000000000000\工作室\受限示例");
        assert_eq!(deep, r"E:\…\工作室\受限示例");
    }

    #[test]
    fn retry_uses_only_the_active_search_location() {
        let path = r"C:\work";
        assert_eq!(
            retry_request(&Scope::All, path),
            json!({"action":"retrySkipped"})
        );
        assert_eq!(
            retry_request(&Scope::Folder, path),
            json!({"action":"retrySkipped", "scope": path})
        );
        assert_eq!(
            retry_request(&Scope::Drives(["E:", "D:"].into()), path),
            json!({"action":"retrySkipped","filters":{"drives":["D:", "E:"]}})
        );
    }

    #[test]
    fn counts_only_selected_drives_and_never_counts_wer_or_retries_twice() {
        let data = json!({"coverage":{
            "denied":8,"busy":1,"other":2,"wer":7,"recovered":3,
            "roots":[
                {"root":"C:\\","denied":8,"wer":7,"recovered":3,"cached":true},
                {"root":"D:\\","busy":1,"other":2}
            ],
            "examples":[{"path":"C:\\private","kind":"denied","code":5}]
        }});
        let c = Page::read(&data).coverage;
        assert_eq!(c.skipped(&Scope::All), 11);
        assert_eq!(c.skipped(&Scope::Drives(["D:"].into())), 3);
        assert_eq!(c.skipped(&Scope::Drives(["E:"].into())), 0);
        assert_eq!(c.skipped(&Scope::Folder), 0);
        assert!(c.roots[0].cached);
        assert_eq!(c.examples[0].code, Some(5));
    }

    #[test]
    fn folder_scope_counts_omissions_in_descendants_and_denied_ancestors() {
        let child = Page::read(&json!({"coverage":{"scopeSkipped":3,"scopeIssue":null}}));
        assert_eq!(child.coverage.skipped(&Scope::Folder), 3);
        assert!(child.coverage.scope_note().is_none());
        let parent = Page::read(&json!({"coverage":{"scopeSkipped":1,"scopeIssue":"denied"}}));
        assert_eq!(parent.coverage.skipped(&Scope::Folder), 1);
        assert!(parent.coverage.scope_note().is_some());
    }

    #[test]
    fn status_only_changes_keep_search_page_and_clear_stale_scope_issues() {
        let mut page = Page::read(&json!({"count":42, "hasMore":true, "scopeCovered":false}));
        assert_eq!(page.coverage.skipped(&Scope::All), 0);
        let status = json!({"coverage":{"scopeIssue":"denied"}, "building":true});
        assert!(page.update_diagnostics(Page::read(&status)));
        assert!(!page.update_diagnostics(Page::read(&status)));
        assert!(page.coverage.scope_note().is_some());
        assert!(page.building);
        assert!(page.active && page.more && !page.covered);
        assert_eq!(page.count, Some(42));
        assert!(page.update_diagnostics(Page::read(&json!({}))));
        assert!(page.coverage.scope_note().is_none());
        assert!(!page.building);
    }
}
