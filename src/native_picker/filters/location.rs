//! Location is a per-pane query constraint. The index owner and its roots
//! never change when the user narrows a search.
use super::super::{Visit, view::hint};
use super::{Browser, Palette, Query, chip, glyph, icon_button, t};
use gpui::{prelude::*, *};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Component, Path, Prefix},
    sync::OnceLock,
};

const LETTERS: [&str; 26] = [
    "A:", "B:", "C:", "D:", "E:", "F:", "G:", "H:", "I:", "J:", "K:", "L:", "M:", "N:", "O:", "P:",
    "Q:", "R:", "S:", "T:", "U:", "V:", "W:", "X:", "Y:", "Z:",
];
type Drives = BTreeSet<&'static str>;

pub(super) fn drive(path: &str) -> Option<&'static str> {
    let Component::Prefix(prefix) = Path::new(path).components().next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    let n = letter.to_ascii_uppercase().checked_sub(b'A')?;
    LETTERS.get(n as usize).copied()
}

fn system_drive() -> Option<&'static str> {
    static SYSTEM: OnceLock<Option<&'static str>> = OnceLock::new();
    *SYSTEM.get_or_init(|| {
        std::env::var("SystemRoot")
            .ok()
            .as_deref()
            .and_then(drive)
            .or_else(|| std::env::var("SystemDrive").ok().as_deref().and_then(drive))
    })
}

#[derive(Clone, Default, PartialEq, Debug)]
pub(in super::super) enum Scope {
    #[default]
    All,
    Folder,
    Drives(Drives),
}

impl Scope {
    pub(in super::super) fn apply(&self, query: &mut Value, path: &str) {
        match self {
            Self::All => {}
            Self::Folder => query["scope"] = json!(path),
            Self::Drives(drives) => query["filters"]["drives"] = json!(drives),
        }
    }

    pub(super) fn caption(&self, path: &str, query: &str) -> String {
        let scope = match self {
            Self::All => t("全盘", "All drives").to_owned(),
            Self::Folder => Path::new(path)
                .file_name()
                .and_then(|p| p.to_str())
                .unwrap_or(path)
                .to_owned(),
            Self::Drives(set) => set.iter().copied().collect::<Vec<_>>().join(" "),
        };
        let query = query.trim();
        if query.is_empty() {
            if *self == Self::All {
                return t("全盘搜索", "Search all drives").to_owned();
            }
            return scope;
        }
        let mut text = query.chars().take(64).collect::<String>();
        if text.len() < query.len() {
            text.push('…');
        }
        format!("{scope} · {text}")
    }

    fn selected(&self) -> Drives {
        match self {
            Self::Drives(set) => set.clone(),
            _ => Drives::new(),
        }
    }

    fn toggle(&self, letter: &'static str) -> Self {
        let mut set = self.selected();
        if !set.remove(letter) {
            set.insert(letter);
        }
        if set.is_empty() {
            Self::All
        } else {
            Self::Drives(set)
        }
    }

    fn for_path(path: &str) -> Self {
        if Path::new(path).parent().is_none()
            && let Some(letter) = drive(path)
        {
            return Self::Drives(Drives::from([letter]));
        }
        Self::Folder
    }
}

impl Query {
    // Keep the selection visible, even when a volume disappears. Returning
    // to all drives is deliberately a user action, never a fallback.
    pub(in super::super) fn location_warning(
        &self,
        roots: &[String],
        path: &str,
        scoped: bool,
    ) -> Option<&'static str> {
        if roots.is_empty() {
            return None;
        } // the async drive probe is still starting
        let covered = |letter: &str| roots.iter().any(|r| drive(r) == Some(letter));
        match &self.scope {
            Scope::Drives(set) if set.iter().any(|d| !covered(d)) => Some(t(
                "所选磁盘中有未纳入索引的位置。",
                "One or more selected drives are outside the index.",
            )),
            Scope::Folder if !scoped && !drive(path).is_some_and(covered) => Some(t(
                "当前目录不在索引范围内。",
                "This folder is outside the index.",
            )),
            _ => None,
        }
    }
}

impl Browser {
    pub(in super::super) fn search_tab_title(&self, cx: &App) -> String {
        self.search
            .query
            .scope
            .caption(&self.session.path, self.filter.read(cx).value().as_ref())
    }

    pub(super) fn choose_scope(&mut self, scope: Scope, w: &mut Window, cx: &mut Context<Self>) {
        if self.search.query.scope != scope {
            self.search.change = Default::default();
            self.search.query.scope = scope;
            self.search.query.offset = 0;
            self.session.reveal.clear();
            self.restore_position = None;
            self.next_selection.clear();
            self.reload(w, cx);
        }
        // Keep an existing caret/selection when switching disks mid-query.
        self.filter.read(cx).focus_handle(cx).focus(w, cx);
        cx.notify();
    }

    pub(in super::super) fn search_in(
        &mut self,
        path: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if path.is_empty() || self.is_shelf_panel() {
            return;
        }
        let mut query = Query::default();
        let mut term = String::new();
        if self.source == "search" {
            query = self.search.snapshot(cx);
            term = self.filter.read(cx).value().to_string();
            query.offset = 0;
        }
        query.scope = Scope::for_path(&path);
        // One history entry. Don't open the directory and then navigate a
        // second time, which would lose the original selection on Back.
        self.remember(cx);
        self.navigate(
            Visit {
                search: query,
                path,
                source: "search".into(),
                filter: term,
                selection: vec![],
                position: Default::default(),
            },
            false,
            w,
            cx,
        );
        self.focus_input(&self.filter, w, cx);
    }

    fn drive_choices(&self, roots: &[String], p: Palette, cx: &Context<Self>) -> Option<Div> {
        let scope = &self.search.query.scope;
        let selected = scope.selected();
        let fixed = roots.iter().filter_map(|r| drive(r)).collect::<Drives>();
        let system = system_drive();
        if selected.is_empty() && fixed.is_empty() {
            return None;
        }
        let mut choices = div().flex().flex_wrap().gap_1().items_center().min_w_0();
        // A disconnected drive must not silently expand the query. Keep
        // its selected button until explicitly removed or reset.
        for &letter in fixed.union(&selected) {
            let active = selected.contains(letter);
            let online = fixed.contains(letter);
            let description = if !online {
                t("当前不可用，点击移除", "Unavailable. Click to remove.")
            } else if active {
                t("从搜索范围移除", "Remove from search")
            } else {
                t(
                    "加入搜索范围，可多选",
                    "Search this drive. Select multiple drives to combine them.",
                )
            };
            let label = format!("{letter}   {description}");
            choices = choices.child(
                div()
                    .id(("search-drive", letter.as_bytes()[0] as usize))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap_1p5()
                    .h(px(26.))
                    .w(px(53.))
                    .rounded_md()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(if active { p.active } else { p.ink })
                    .when(active, |d| d.bg(p.soft).font_weight(FontWeight::MEDIUM))
                    .hover(move |d| {
                        d.bg(if active { p.soft } else { p.over })
                            .text_color(p.active)
                    })
                    .active(move |d| d.bg(p.selected))
                    .child(
                        glyph(if !online {
                            "\u{e7ba}"
                        } else if active {
                            "\u{e73e}"
                        } else {
                            "\u{eda2}"
                        })
                        .w(px(14.))
                        .text_size(px(13.))
                        .text_color(if !online {
                            p.warning
                        } else if active {
                            p.active
                        } else {
                            p.subtle
                        }),
                    )
                    .child(letter)
                    .tooltip(hint(label, ""))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.choose_scope(s.search.query.scope.toggle(letter), w, cx)
                    })),
            );
        }
        if let Some(skip) = system
            && fixed.len() > 1
            && fixed.contains(skip)
        {
            let others = fixed.into_iter().filter(|&d| d != skip).collect::<Drives>();
            let active = others == selected;
            let hint_text = others.iter().copied().collect::<Vec<_>>().join("  ");
            choices = choices.child(
                chip(13 * 32, t("非系统盘", "Non-system drives"), active, p)
                    .role(Role::Button)
                    .aria_label(t("非系统盘", "Non-system drives"))
                    .tooltip(hint(hint_text, ""))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.choose_scope(
                            if active {
                                Scope::All
                            } else {
                                Scope::Drives(others.clone())
                            },
                            w,
                            cx,
                        )
                    })),
            );
        }
        Some(choices)
    }

    pub(super) fn drive_strip(
        &self,
        roots: &[String],
        p: Palette,
        stacked: bool,
        width: f32,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let choices = self.drive_choices(roots, p, cx)?;
        Some(
            div()
                .flex()
                .flex_none()
                .min_w_0()
                .when(stacked, |d| d.flex_col().gap_1())
                .child(
                    div()
                        .pl_1()
                        .flex_none()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(p.dim)
                        .when(!stacked, |d| d.w(px(width)).pt_1())
                        .child(t("磁盘", "Drives")),
                )
                .child(
                    choices.when(!stacked, |d| d.flex_1()).child(
                        div()
                            .text_size(px(11.))
                            .px_1()
                            .line_height(px(18.))
                            .text_color(p.subtle)
                            .child(t("可多选", "Multi-select")),
                    ),
                ),
        )
    }

    pub(super) fn drive_summary(&self, p: Palette, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let Scope::Drives(set) = &self.search.query.scope else {
            return None;
        };
        let label = set.iter().copied().collect::<Vec<_>>().join("  ");
        let tip = format!("{label}   {}", t("清除磁盘筛选", "Clear drive filter"));
        Some(
            div()
                .id("selected-drives")
                .flex()
                .gap_1()
                .items_center()
                .role(Role::Button)
                .aria_label(tip.clone())
                .rounded_md()
                .h(px(24.))
                .px_2()
                .min_w_0()
                .max_w(px(149.))
                .text_color(p.active)
                .bg(p.soft)
                .hover(move |s| s.bg(p.over))
                .child(div().min_w_0().truncate().child(label))
                .child(glyph("\u{e711}").text_size(px(10.)))
                .tooltip(hint(tip, ""))
                .on_click(cx.listener(|s, _, w, cx| {
                    cx.stop_propagation();
                    s.choose_scope(Scope::All, w, cx)
                })),
        )
    }

    pub(in super::super) fn picker_search_controls(
        &self,
        roots: &[String],
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let selected = &self.search.query.scope;
        let button = |id, label, value: Scope| {
            chip(id, label, *selected == value, p).on_click(cx.listener(move |s, _, w, cx| {
                cx.stop_propagation();
                s.choose_scope(value.clone(), w, cx)
            }))
        };
        let all = button(0, t("全盘", "All drives"), Scope::All);
        let folder = button(
            1,
            t("当前目录及子目录", "Current folder and subfolders"),
            Scope::Folder,
        );
        let drives = self.drive_choices(roots, p, cx);
        let page = &self.search.page;
        let offset = self.search.query.offset;
        let live = page.active && !self.busy;
        let paged = live && (offset > 0 || page.more);
        let step = |next: bool| {
            let (id, glyph, label, key, enabled) = if next {
                (
                    "picker-next",
                    "\u{e76c}",
                    t("下一页", "Next page"),
                    "Alt+PageDown",
                    page.more,
                )
            } else {
                (
                    "picker-prev",
                    "\u{e76b}",
                    t("上一页", "Previous page"),
                    "Alt+PageUp",
                    offset > 0,
                )
            };
            icon_button(id, glyph, p)
                .role(Role::Button)
                .aria_label(label)
                .tooltip(hint(label, key))
                .when(!enabled, |b| b.opacity(0.35))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.filter_click(9, usize::from(next), w, cx);
                    }))
                })
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .px_3()
            .py_1()
            .gap_1()
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.divider)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .max_h(px(88.))
                    .id("picker-search-scope")
                    .overflow_y_scroll()
                    .child(all)
                    .child(folder)
                    .when_some(drives, |d, v| d.child(v)),
            )
            .when(live && page.suggested, |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.active)
                        .child(if page.limited {
                            t("部分模糊结果", "Partial fuzzy results")
                        } else {
                            t("模糊搜索结果", "Approximate matches")
                        }),
                )
            })
            .when(paged, |d| d.child(step(false)))
            .when(live && !self.rows.is_empty(), |d| {
                let number = offset / super::LIMIT + 1;
                let total = page.count.map_or_else(|| "…".into(), |n| n.to_string());
                let label = if !paged {
                    super::super::view::item_count(self.rows.len())
                } else if self.pane_width < 620. {
                    page.count.map_or_else(
                        || number.to_string(),
                        |n| format!("{number}/{}", n.div_ceil(super::LIMIT as u64).max(1)),
                    )
                } else {
                    format!("{}–{} / {total}", offset + 1, offset + self.rows.len())
                };
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.dim)
                        .px_1()
                        .child(label),
                )
            })
            .when(paged, |d| d.child(step(true)))
            .when(live && self.selected.len() == 1, |d| {
                d.child(
                    icon_button("picker-location", "\u{e8da}", p)
                        .role(Role::Button)
                        .aria_label(t("打开所在位置", "Open file location"))
                        .tooltip(hint(t("打开所在位置", "Open file location"), "Ctrl+Enter"))
                        .on_click(cx.listener(|s, _, w, cx| s.locate_result(w, cx))),
                )
            })
            .when_some(
                self.coverage_badge(p, self.pane_width < 650., cx),
                |d, badge| d.child(badge),
            )
            .child(
                icon_button("close-source", "\u{e711}", p)
                    .role(Role::Button)
                    .aria_label(t("关闭搜索", "Close search"))
                    .tooltip(hint(t("关闭搜索", "Close search"), "Alt+←"))
                    .on_click(cx.listener(|s, _, w, cx| s.history(true, w, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Query, Scope, drive};
    use serde_json::json;
    #[test]
    fn locations_are_exclusive_and_can_be_changed_without_changing_index_roots() {
        let mut q = Query {
            scope: Scope::Folder,
            ..Query::default()
        };
        q.scope = q.scope.toggle("E:").toggle("D:");
        assert!(q.request("", r"C:\", false).unwrap().is_none());
        let v = q.request("photo", r"C:\", false).unwrap().unwrap();
        assert_eq!(v["filters"]["drives"], json!(["D:", "E:"]));
        assert!(v.get("scopes").is_none() && v.get("scope").is_none());
        assert_eq!(q.count(), 1);
        q.scope = q.scope.toggle("D:").toggle("E:");
        assert_eq!(q.scope, Scope::All);
        assert_eq!(q.count(), 0);
        let mut picker = json!({"filters":{"kind":"file","extensions":["pdf"]}});
        Scope::All.toggle("D:").apply(&mut picker, r"C:\");
        assert_eq!(
            picker["filters"],
            json!({"drives":["D:"],"kind":"file","extensions":["pdf"]})
        );
    }
    #[test]
    fn tab_labels_distinguish_identical_terms_across_scopes() {
        let set = Scope::All.toggle("E:").toggle("D:");
        assert_eq!(set.caption(r"C:\工作", "  合同 "), "D: E: · 合同");
        assert_eq!(set.caption("", ""), "D: E:");
        assert_eq!(Scope::Folder.caption(r"C:\工作", "合同"), "工作 · 合同");
        assert_eq!(drive("x:/"), Some("X:"));
        assert_eq!(drive("notes"), None);
    }
    #[test]
    fn outside_or_disconnected_locations_are_not_silently_widened() {
        let mut q = Query {
            scope: Scope::All.toggle("D:").toggle("Z:"),
            ..Default::default()
        };
        let roots = vec![r"D:\data".to_owned()];
        assert!(q.location_warning(&roots, "", true).is_some());
        assert!(q.location_warning(&[], "", false).is_none());
        assert_eq!(
            q.request("name", "", false).unwrap().unwrap()["filters"]["drives"],
            json!(["D:", "Z:"])
        );
        q.scope = Scope::Folder;
        assert!(q.location_warning(&roots, r"\\host\share", false).is_some());
        assert!(q.location_warning(&roots, r"D:\data", false).is_none());
    }
    #[test]
    fn folder_scope_and_verbatim_roots_are_distinguished() {
        assert_eq!(drive(r"\\?\d:\root"), Some("D:"));
        assert_eq!(drive(r"\\nas\D$\docs"), None);
        assert_eq!(Scope::for_path(r"D:\"), Scope::All.toggle("D:"));
        assert_eq!(Scope::for_path(r"d:\folder"), Scope::Folder);
        assert_eq!(Scope::for_path(r"\\server\share"), Scope::Folder);
    }
}
