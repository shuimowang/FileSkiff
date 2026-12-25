use super::*;

#[derive(Clone)]
struct DragTab {
    owner: EntityId,
    id: usize,
    title: String,
    palette: Palette,
}

impl Render for DragTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .px_3()
            .py_1()
            .rounded_md()
            .shadow_md()
            .bg(self.palette.soft)
            .text_color(self.palette.ink)
            .text_size(px(13.))
            .max_w(px(190.))
            .truncate()
            .child(self.title.clone())
    }
}

enum Target {
    Tab(usize),
    Place(String),
}

pub(super) struct Menu {
    target: Target,
    at: Point<Pixels>,
    cursor: Option<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum NavAction {
    Open,
    NewTab,
    SearchHere,
    Pin,
    Unpin,
    Duplicate,
    Window,
    Copy,
    Reopen,
    Others,
    Close,
}

impl NavAction {
    fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Pin => (t("添加到常用位置", "Add to favorites"), "\u{e734}"),
            Self::Unpin => (t("从常用位置移除", "Remove from favorites"), "\u{e735}"),
            Self::Open => (t("打开", "Open"), "\u{e8e5}"),
            Self::SearchHere => (t("在此处搜索", "Search here"), "\u{e721}"),
            Self::NewTab => (t("在新标签页中打开", "Open in new tab"), "\u{e710}"),
            Self::Duplicate => (t("复制标签页", "Duplicate tab"), "\u{e8c8}"),
            Self::Window => (t("新建窗口", "New window"), "\u{e78b}"),
            Self::Copy => (t("复制路径", "Copy path"), "\u{e71b}"),
            Self::Reopen => (t("重新打开关闭的标签页", "Reopen closed tab"), "\u{e7a7}"),
            Self::Others => (t("关闭其他标签页", "Close other tabs"), "\u{e8bb}"),
            Self::Close => (t("关闭标签页", "Close tab"), "\u{e711}"),
        }
    }
}

impl Workspace {
    fn nav_blocked(&self, cx: &App) -> bool {
        self.locked(cx)
            || self.task_panel
            || self.settings.is_some()
            || self.viewer.is_some()
            || self.services.is_some()
    }

    pub(super) fn place_menu(&mut self, path: String, at: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.nav_blocked(cx) {
            self.tab_menu = Some(Menu {
                target: Target::Place(path),
                at,
                cursor: None,
            });
            cx.notify();
        }
    }

    pub(super) fn tab_controls(
        &self,
        row: Stateful<Div>,
        id: usize,
        title: String,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let owner = cx.entity().entity_id();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                w.prevent_default();
                if !s.nav_blocked(cx) && !cx.has_active_drag() {
                    s.tab_menu = Some(Menu {
                        target: Target::Tab(id),
                        at: e.position,
                        cursor: None,
                    });
                    cx.notify();
                }
            }),
        )
        .on_drag(
            DragTab {
                owner,
                id,
                title,
                palette: p,
            },
            |drag, _, _, cx| cx.new(|_| drag.clone()),
        )
        .drag_over::<DragTab>(move |style, drag, _, _| {
            if drag.owner == owner && drag.id != id {
                style.bg(p.soft).border_color(p.active)
            } else {
                style
            }
        })
        .on_drop(cx.listener(move |s, drag: &DragTab, _, cx| {
            cx.stop_propagation();
            if drag.owner != owner || drag.id == id || s.nav_blocked(cx) {
                return;
            }
            let Some(from) = s.tabs.iter().position(|t| t.id == drag.id) else {
                return;
            };
            let Some(to) = s.tabs.iter().position(|t| t.id == id) else {
                return;
            };
            // Move the pane entities themselves, preserving selections, jobs and focus.
            let active = s.tabs[s.active].id;
            let moved = s.tabs.remove(from);
            s.tabs.insert(to, moved);
            s.active = s.tabs.iter().position(|t| t.id == active).unwrap();
            s.tab_scroll.scroll_to_item(to);
            cx.notify();
        }))
    }

    fn nav_actions(&self, menu: &Menu, cx: &App) -> Vec<(NavAction, bool)> {
        use self::NavAction::*;
        let space = self.tabs.len() < 24;
        let Target::Tab(id) = menu.target else {
            let mut rows = vec![
                (Open, true),
                (NewTab, space),
                (Window, true),
                (SearchHere, true),
                (Copy, true),
            ];
            let browser = self.current();
            let pane = browser.read(cx);
            if let Target::Place(ref path) = menu.target
                && let Some(on) = pane.is_favorite_path(path, cx)
            {
                rows.push((if on { Unpin } else { Pin }, !pane.favorites.saving(cx)));
            }
            return rows;
        };
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        if tab.current().view.read(cx).source.is_empty() {
            rows.extend([(Duplicate, space), (Window, true), (Copy, true)]);
        }
        let can_close_others =
            self.tabs.len() > 1 && !self.tabs.iter().any(|t| t.id != id && self.has_work(t, cx));
        rows.extend([
            (Reopen, space && !self.closed.is_empty()),
            (Others, can_close_others),
            (Close, !self.has_work(tab, cx)),
        ]);
        rows
    }

    fn run_nav(&mut self, action: NavAction, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.tab_menu.take() else {
            return;
        };
        cx.notify();
        if self.nav_blocked(cx) || !self.nav_actions(&menu, cx).contains(&(action, true)) {
            return;
        }
        let (index, path) = match menu.target {
            Target::Tab(id) => {
                let Some(i) = self.tabs.iter().position(|t| t.id == id) else {
                    return;
                };
                (i, self.tabs[i].current().view.read(cx).session.path.clone())
            }
            Target::Place(path) => (self.active, path),
        };
        self.drawer = false;
        match action {
            NavAction::Pin | NavAction::Unpin => self
                .current()
                .update(cx, |b, cx| b.toggle_favorite_path(path, cx)),
            NavAction::Open => {
                self.focus_folder(w, cx);
                self.current().update(cx, |b, cx| b.go(path, w, cx));
            }
            NavAction::SearchHere => {
                self.focus_folder(w, cx);
                self.current().update(cx, |b, cx| b.search_in(path, w, cx));
            }
            NavAction::NewTab | NavAction::Duplicate => self.new_tab(path, w, cx),
            NavAction::Window => {
                if let Err(e) = spawn_window(&path, &self.current().read(cx).session.roots, true) {
                    self.status = e;
                }
            }
            NavAction::Copy => cx.write_to_clipboard(ClipboardItem::new_string(path)),
            NavAction::Reopen => self.reopen(w, cx),
            NavAction::Close => self.close_tab(index, w, cx),
            NavAction::Others => {
                for i in (0..self.tabs.len()).rev() {
                    if i != index {
                        self.close_tab(i, w, cx);
                    }
                }
            }
        }
    }

    pub(super) fn menu_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = &self.tab_menu else { return };
        let rows = self.nav_actions(menu, cx);
        let cursor = menu.cursor;
        cx.stop_propagation();
        w.prevent_default();
        match e.keystroke.key.as_str() {
            "up" | "down" if !rows.is_empty() => {
                let n = rows.len();
                let forward = e.keystroke.key == "down";
                let start = cursor.unwrap_or(if forward { n - 1 } else { 0 });
                let next = (1..=n)
                    .map(|d| {
                        if forward {
                            (start + d) % n
                        } else {
                            (start + n - d) % n
                        }
                    })
                    .find(|&i| rows[i].1);
                if let Some(menu) = &mut self.tab_menu {
                    menu.cursor = next;
                }
            }
            "enter" => {
                if let Some(&(action, true)) = cursor.and_then(|i| rows.get(i)) {
                    self.run_nav(action, w, cx);
                }
            }
            "escape" | "tab" => self.tab_menu = None,
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn render_tab_menu(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.tab_menu.as_ref()?;
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px(230.))
            .p_1()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(13.))
            .border_1()
            .border_color(p.edge)
            .rounded_lg()
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|s, _, w, cx| {
                s.tab_menu = None;
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            }));
        for (i, (action, enabled)) in self.nav_actions(menu, cx).into_iter().enumerate() {
            let (label, mark) = action.label();
            if matches!(action, NavAction::Others) {
                panel = panel.child(div().h(px(1.)).my_1().bg(p.edge));
            }
            panel = panel.child(
                div()
                    .id(("tab-action", i))
                    .flex()
                    .gap_2()
                    .items_center()
                    .h(px(30.))
                    .px_2()
                    .rounded_md()
                    .when(!enabled, |d| d.opacity(0.45))
                    .when(menu.cursor == Some(i), |d| d.bg(p.soft))
                    .when(enabled, |d| {
                        d.cursor_pointer()
                            .hover(move |d| d.bg(p.over))
                            .on_click(cx.listener(move |s, _, w, cx| {
                                cx.stop_propagation();
                                s.run_nav(action, w, cx);
                            }))
                    })
                    .child(glyph(mark).text_color(p.dim).w(px(19.)))
                    .child(label),
            );
        }
        Some(
            deferred(
                anchored()
                    .position(menu.at)
                    .snap_to_window_with_margin(px(8.))
                    .child(panel),
            )
            .with_priority(4)
            .into_any_element(),
        )
    }
}
