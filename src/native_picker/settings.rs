//! Modal preferences for the native workspace. Read the shared profile on
//! entry and apply only committed changes, including edits made by another
//! window. Never replace its saved tabs or background registrations.
use super::{
    appearance::{BODY, CONTROL, LINE, META},
    system_settings::SystemSettings,
    view::{Palette, glyph, icon_button},
    *,
};
use gpui_component::{
    Disableable, FocusTrapElement, scroll::ScrollableElement, switch::Switch, tooltip::Tooltip,
};
mod about;
mod choice;
use choice::{Choices, Field};
mod commands;
mod maintenance;
mod shortcuts;
mod welcome;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Options {
    pub(super) shortcuts: keys::Keymap,
    pub(super) extensions: bool,
    pub(super) picker_selection: bool,
    pub(super) explorer_pins: bool,
    pub(super) protected: bool,
    pub(super) tips: bool,
    pub(super) hidden: bool,
    pub(super) preview: bool,
    theme: &'static str,
    pub(super) language: &'static str,
    pub(super) autoplay: bool,
    pub(super) restore: bool,
    pub(super) startup_window: &'static str,
}
impl Options {
    pub(super) fn read(p: &Value) -> Self {
        Self {
            shortcuts: keys::Keymap::read(&p["shortcuts"]),
            extensions: p["showExtensions"] != false,
            picker_selection: p["pickerSelection"] != false,
            explorer_pins: p["explorerPins"] != false,
            tips: p["showTips"] != false,
            protected: p["showProtected"] == true,
            hidden: p["showHidden"] == true,
            preview: p["preview"] == true,
            autoplay: p["autoPlay"] != false,
            restore: p["restoreTabs"] != false,
            startup_window: match p["startupWindow"].as_str() {
                Some("maximized") => "maximized",
                Some("centered") => "centered",
                _ => "remember",
            },
            theme: match p["theme"].as_str() {
                Some("dark") => "dark",
                Some("light") => "light",
                _ => "system",
            },
            language: p["language"]
                .as_str()
                .and_then(crate::i18n::supported_preference)
                .unwrap_or("system"),
        }
    }
    pub(super) fn follows_system(&self) -> bool {
        self.theme == "system"
    }
    pub(super) fn dark(&self, cx: &App) -> bool {
        self.theme == "dark"
            || (self.follows_system()
                && matches!(
                    cx.window_appearance(),
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                ))
    }
}

fn edit(
    storage: PathBuf,
    roots: &[String],
    change: Option<(&str, Value)>,
) -> Result<Options, String> {
    let prefs = Preferences::new(storage, true);
    let mut saved = favorites::load(&prefs, roots)?;
    if let Some((key, value)) = change {
        prefs.begin(&saved)?;
        saved["prefs"][key] = value;
        prefs.save(2, &saved)?;
        // Read the merged snapshot in case a second workspace changed another key.
        saved = favorites::load(&prefs, roots)?;
    }
    Ok(Options::read(&saved["prefs"]))
}

pub(super) enum Event {
    Changed(Options),
    Uninstall,
    Close,
}
impl EventEmitter<Event> for Settings {}
#[derive(Default, Clone)]
pub(super) struct FocusRows(
    std::rc::Rc<std::cell::RefCell<std::collections::HashMap<&'static str, FocusRow>>>,
);
#[derive(Clone)]
struct FocusRow {
    focus: FocusHandle,
    bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
}
impl FocusRows {
    // GPUI switches create their own focus handle. Track the enclosing row
    // so keyboard traversal reveals its description as well as the switch.
    pub(super) fn track(&self, key: &'static str, row: Div, cx: &mut App) -> Div {
        let slot = self
            .0
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| FocusRow {
                focus: cx.focus_handle(),
                bounds: Default::default(),
            })
            .clone();
        row.relative().track_focus(&slot.focus).child(
            canvas(move |bounds, _, _| slot.bounds.set(bounds), |_, _, _, _| {})
                .absolute()
                .inset_0(),
        )
    }
    fn reveal(&self, scroll: &ScrollHandle, w: &mut Window, cx: &App) {
        let Some(rect) = self
            .0
            .borrow()
            .values()
            .find(|s| s.focus.contains_focused(w, cx))
            .map(|s| s.bounds.get())
        else {
            return;
        };
        let area = scroll.bounds();
        if area.size.height <= px(0.) || rect.size.height <= px(0.) {
            return;
        }
        let gap = px(4.);
        let delta = if rect.top() < area.top() + gap {
            area.top() + gap - rect.top()
        } else if rect.bottom() > area.bottom() - gap {
            area.bottom() - gap - rect.bottom()
        } else {
            return;
        };
        let before = scroll.offset();
        scroll.set_offset(point(before.x, (before.y + delta).min(px(0.))));
        w.refresh();
    }
}
pub(super) struct Settings {
    storage: PathBuf,
    roots: Vec<String>,
    options: Options,
    focus: FocusHandle,
    focus_rows: FocusRows,
    page: &'static str,
    dark: bool,
    system: Entity<SystemSettings>,
    shortcuts: Entity<shortcuts::Shortcuts>,
    about: Entity<about::About>,
    maintenance: maintenance::Maintenance,
    wizard: welcome::Wizard,
    commands: Entity<commands::Commands>,
    pending: bool,
    close_pending: bool,
    error: String,
    scroll: ScrollHandle,
    choices: Choices,
}
fn pages() -> [(&'static str, &'static str, &'static str); 8] {
    [
        ("general", "\u{e713}", t("常规", "General")),
        ("files", "\u{e8b7}", t("文件与预览", "Files & preview")),
        ("indexing", "\u{e721}", t("搜索与索引", "Search & indexing")),
        ("desktop", "\u{e7f4}", t("青屿桌面", "FileSkiff Desktop")),
        ("integration", "\u{e770}", t("系统集成", "Integration")),
        (
            "shortcuts",
            "\u{e765}",
            t("键盘快捷键", "Keyboard shortcuts"),
        ),
        (
            "maintenance",
            "\u{e74d}",
            t("清理与卸载", "Cleanup & uninstall"),
        ),
        ("about", "\u{e946}", t("关于", "About")),
    ]
}
impl Settings {
    pub(super) fn new(
        session: &Session,
        index: &Arc<OnceLock<crate::index::IndexService>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let dark = session.dark;
        let storage = session.storage.clone();
        let roots = session.roots.clone();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let focus_rows = FocusRows::default();
        // Root resolves Tab before a raw KeyDown handler when an input owns
        // the binding. Reveal the final focus, not intermediate candidates.
        cx.observe_keystrokes(|s: &mut Self, e, w, cx| {
            if e.keystroke.key == "tab" && s.focus.contains_focused(w, cx) {
                s.focus_rows.reveal(&s.scroll, w, cx);
            }
        })
        .detach();
        let system = cx.new(|cx| {
            SystemSettings::new(
                focus_rows.clone(),
                storage.clone(),
                roots.clone(),
                Arc::downgrade(index),
                dark,
                w,
                cx,
            )
        });
        // Defer an Esc pressed while a system write is finishing.
        cx.observe(&system, |s, _, cx| {
            if s.close_pending && !s.busy(cx) {
                s.close(cx)
            } else if matches!(s.page, "desktop" | "integration" | "indexing") {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(
            &system,
            w,
            |s, _, evt: &super::system_settings::HelpTopic, w, cx| {
                if s.page == "integration" {
                    s.change_page("commands", w, cx);
                    s.commands
                        .update(cx, |cmd, cx| cmd.show_topic(evt.0, w, cx));
                }
            },
        )
        .detach();
        let about = cx.new(|cx| about::About::new(dark, !roots.is_empty(), cx));
        let shortcuts = cx.new(|cx| shortcuts::Shortcuts::new(w, cx));
        cx.subscribe_in(&shortcuts, w, |s, _, map: &keys::Keymap, w, cx| {
            s.request(Some(("shortcuts", map.value())), w, cx);
        })
        .detach();
        cx.observe(&about, |s, _, cx| {
            if s.close_pending && !s.busy(cx) {
                s.close(cx);
            }
            cx.notify();
        })
        .detach();
        let mut s = Self {
            storage,
            roots,
            system,
            options: session.options.clone(),
            focus,
            focus_rows,
            page: "general",
            dark,
            shortcuts,
            about,
            maintenance: maintenance::Maintenance::new(),
            wizard: welcome::Wizard::default(),
            commands: cx.new(|cx| commands::Commands::new(w, cx)),
            pending: false,
            close_pending: false,
            error: String::new(),
            scroll: ScrollHandle::new(),
            choices: Choices::new(cx),
        };
        s.update_page(w, cx);
        s.request(None, w, cx);
        s
    }
    pub(super) fn busy(&self, cx: &App) -> bool {
        self.pending || self.system.read(cx).busy() || self.about.read(cx).busy()
    }
    pub(super) fn error(&mut self, message: String, cx: &mut Context<Self>) {
        self.error = message;
        cx.notify();
    }
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.busy(cx) {
            self.close_pending = true;
            cx.notify();
            return;
        }
        if self.page == "welcome" {
            self.finish_setup(false, cx);
            return;
        }
        if self.page == "commands" {
            self.page = "integration";
            self.system
                .update(cx, |s, cx| s.select("integration", self.dark, cx));
            cx.notify();
            return;
        }
        cx.emit(Event::Close);
    }
    pub(super) fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == "desktop" && self.system.update(cx, |s, cx| s.widget_key(e, cx)) {
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if self.page == "shortcuts" && self.shortcuts.update(cx, |s, cx| s.key(e, w, cx)) {
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        if self.choice_key(e, w, cx) {
            self.focus_rows.reveal(&self.scroll, w, cx);
            cx.stop_propagation();
            w.prevent_default();
            return;
        }
        let Some(event) = keys::route(e, cx, |scope, key| {
            scope == keys::Scope::Main && matches!(key, "F10" | "Ctrl+,")
        }) else {
            return;
        };
        let k = &event.keystroke;
        if k.key == "escape"
            || (k.key == "f10" && !k.modifiers.modified())
            || (matches!(k.key.as_str(), "," | "comma")
                && k.modifiers.control
                && !k.modifiers.shift
                && !k.modifiers.alt)
        {
            if !e.is_held {
                self.close(cx)
            }
            cx.stop_propagation();
        }
    }
    fn change_page(&mut self, page: &'static str, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == page {
            return;
        }
        self.choices.dismiss();
        if self.page == "about" {
            self.about.update(cx, |s, _| s.leave());
        }
        self.page = page;
        self.maintenance.confirm = false;
        self.error.clear();
        if page == "maintenance" {
            self.scan(false, cx);
        }
        self.scroll = ScrollHandle::new();
        self.focus.focus(w, cx);
        self.update_page(w, cx);
        cx.notify();
    }
    pub(super) fn appearance(&mut self, dark: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.dark != dark {
            self.dark = dark;
            self.update_page(w, cx);
            cx.notify();
        }
    }
    fn update_page(&self, w: &mut Window, cx: &mut Context<Self>) {
        self.system
            .update(cx, |s, cx| s.select(self.page, self.dark, cx));
        match self.page {
            "shortcuts" => self.shortcuts.update(cx, |s, cx| {
                s.sync(&self.options.shortcuts, self.pending, cx);
                s.select(self.dark, w, cx);
            }),
            "commands" => self.commands.update(cx, |s, cx| s.select(self.dark, w, cx)),
            "about" => self.about.update(cx, |s, cx| s.select(self.dark, cx)),
            _ => {}
        }
    }
    fn request(
        &mut self,
        change: Option<(&'static str, Value)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending {
            return;
        }
        self.pending = true;
        self.shortcuts
            .update(cx, |s, cx| s.sync(&self.options.shortcuts, true, cx));
        self.error.clear();
        cx.notify();
        let storage = self.storage.clone();
        let roots = self.roots.clone();
        let work = cx
            .background_executor()
            .spawn(async move { edit(storage, &roots, change) });
        cx.spawn_in(w, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.pending = false;
                match result {
                    Ok(new) => {
                        if new != s.options || new.dark(cx) != s.dark {
                            let appearance_changed =
                                s.options.language != new.language || s.dark != new.dark(cx);
                            s.dark = new.dark(cx);
                            crate::i18n::select(new.language);
                            keys::install(new.shortcuts.clone(), cx);
                            s.options = new.clone();
                            if s.page != "shortcuts" || appearance_changed {
                                s.update_page(w, cx);
                            }
                            cx.emit(Event::Changed(new));
                        }
                    }
                    Err(e) => {
                        s.error = e;
                        s.close_pending = false;
                    }
                }
                s.shortcuts
                    .update(cx, |v, cx| v.sync(&s.options.shortcuts, false, cx));
                if s.close_pending {
                    s.close(cx)
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn switch(
        &self,
        key: &'static str,
        on: bool,
        title: &'static str,
        detail: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let enabled = !self.pending && (key != "showProtected" || self.options.hidden);
        let detail = match key {
            "showHidden" => Some((keys::Scope::Main, "Ctrl+H")),
            "preview" => Some((keys::Scope::Main, "F8")),
            "autoPlay" => Some((keys::Scope::Media, "K")),
            _ => None,
        }
        .map_or_else(
            || detail.to_string(),
            |(scope, slot)| {
                let text = self.options.shortcuts.label(scope, slot);
                if text.is_empty() {
                    String::new()
                } else {
                    detail.replace(slot, &text)
                }
            },
        );
        self.focus_rows
            .track(
                key,
                preference_row(p, !matches!(key, "showHidden" | "preview")),
                cx,
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when(!enabled, |d| d.text_color(p.dim))
                    .child(title)
                    .when(!detail.is_empty(), |d| d.child(note(detail, p))),
            )
            .child(
                Switch::new(key)
                    .checked(on)
                    .disabled(!enabled)
                    .color(p.active)
                    .accessibility_label(title)
                    .on_change(cx.listener(move |s, v: &bool, w, cx| {
                        if enabled && *v != on {
                            s.request(Some((key, json!(v))), w, cx)
                        }
                    })),
            )
    }
    fn files(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let o = &self.options;
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section_title(t("文件", "Files"), p))
            .child(
                card(p)
                    .child(self.switch(
                        "showHidden",
                        o.hidden,
                        t("显示隐藏文件", "Show hidden files"),
                        t(
                            "应用到所有标签页。Ctrl+H 可临时切换当前栏。",
                            "Applies to all tabs. Ctrl+H toggles only the current pane.",
                        ),
                        p,
                        cx,
                    ))
                    .child(self.switch(
                        "showProtected",
                        o.protected,
                        t("显示受保护的系统文件", "Show protected system files"),
                        t(
                            "需先显示隐藏文件。请谨慎操作系统文件。",
                            "Requires hidden files. Take care when changing system files.",
                        ),
                        p,
                        cx,
                    ))
                    .child(self.switch(
                        "showExtensions",
                        o.extensions,
                        t("显示文件扩展名", "Show file extensions"),
                        t(
                            "在原生窗口中，程序、脚本和快捷方式等仍会显示后缀。",
                            "The native window keeps suffixes for programs, scripts and shortcuts.",
                        ),
                        p,
                        cx,
                    ))
                    .child(self.switch(
                        "explorerPins",
                        o.explorer_pins,
                        t("双向同步 Windows 快速访问","Sync Quick access with Windows"),
                        t("在青屿收藏或取消收藏本地文件夹时，同步更新资源管理器。切回窗口或按 F5 读取 Windows 的更改。","Pin or unpin local folders in either app. Return to FileSkiff or press F5 to see changes from Windows."),
                        p,cx,
                    ))
                    .child(self.switch(
                        "pickerSelection",
                        o.picker_selection,
                        t("在文件选择器中显示「青屿已选」", "Show the FileSkiff selection in the file picker"),
                        t("仅提示主窗口活动栏选中的单个文件，确认后才提交。", "Suggest one file from the active pane. Nothing is sent until you confirm."),
                        p,
                        cx,
                    ))
                    .child(self.switch(
                        "showTips",
                        o.tips,
                        t("显示悬停提示", "Show tooltips"),
                        t(
                            "在窗口或桌面组件中悬停文件，查看完整名称、大小、修改时间和位置。",
                            "Pause over a file in a window or desktop widget to see its name, size, date and location.",
                        ),
                        p,
                        cx,
                    )),
            )
            .child(section_title(t("预览", "Preview"), p).mt(px(8.)))
            .child(
                card(p)
                    .child(self.switch(
                        "preview",
                        o.preview,
                        t("显示预览栏", "Show preview pane"),
                        t(
                            "打开窗口时显示右侧预览。按 F8 可临时切换。",
                            "Show the preview pane on startup. Toggle it with F8.",
                        ),
                        p,
                        cx,
                    ))
                    .child(self.switch(
                        "autoPlay",
                        o.autoplay,
                        t("自动播放音视频", "Autoplay media"),
                        t(
                            "打开空格预览时自动播放。关闭后按 K 开始播放。",
                            "Play automatically in Space preview. When off, press K to start.",
                        ),
                        p,
                        cx,
                    )),
            )
    }

    fn general(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut choices = div().flex().gap_3();
        for (key, title) in [
            ("system", t("跟随系统", "System")),
            ("light", t("浅色", "Light")),
            ("dark", t("深色", "Dark")),
        ] {
            let active = key == self.options.theme;
            choices = choices.child(
                div()
                    .id(key)
                    .role(Role::Button)
                    .aria_label(title)
                    .aria_selected(active)
                    .tab_index(0)
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(7.))
                    .rounded_lg()
                    .pb(px(4.))
                    .cursor_pointer()
                    .hover(move |d| d.bg(p.over))
                    .focus_visible(move |d| d.bg(p.soft))
                    .child(
                        div()
                            .h(px(if self.page == "welcome" { 72. } else { 92. }))
                            .w_full()
                            .flex()
                            .justify_center()
                            .items_end()
                            .overflow_hidden()
                            .rounded_lg()
                            .border_2()
                            .border_color(if active { p.active } else { p.divider })
                            .bg(Palette::new(key != "light").edge)
                            .child(
                                div()
                                    .flex()
                                    .w(relative(0.82))
                                    .h(relative(0.85))
                                    .rounded_t_md()
                                    .shadow_md()
                                    .overflow_hidden()
                                    .child(sample(key == "dark", true))
                                    .child(sample(key != "light", false)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(BODY))
                            .text_color(if active { p.active } else { p.dim })
                            .child(
                                div()
                                    .size(px(12.))
                                    .flex_none()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(if active { p.active } else { p.subtle })
                                    .when(active, |d| d.border_4()),
                            )
                            .child(title),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !active {
                            s.request(Some(("theme", json!(key))), w, cx)
                        }
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(section_title(t("外观", "Appearance"), p))
            .child(choices)
            .child(card(p).child(self.choice_row(Field::Language, p, cx)).when(
                self.page != "welcome",
                |d| {
                    d.child(self.choice_row(Field::Startup, p, cx))
                        .child(self.switch(
                            "restoreTabs",
                            self.options.restore,
                            t("启动时恢复标签页", "Restore tabs on startup"),
                            t(
                                "下次启动时继续浏览上次的目录。",
                                "Restore the folders from your previous session.",
                            ),
                            p,
                            cx,
                        ))
                },
            ))
            .when(self.page != "welcome", |d| d.child(self.system.clone()))
    }
}
// A group sits one step above the page. Separators run only between
// the content edges, leaving the outside corners entirely to the group.
pub(super) fn card(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .w_full()
        .min_w_0()
        .bg(p.group)
        .border_1()
        .border_color(p.edge)
        .rounded(px(9.))
        .px(px(16.))
}
pub(super) fn note(text: impl Into<SharedString>, p: Palette) -> Div {
    let text: SharedString = text.into();
    div()
        .text_size(px(META))
        .line_height(px(18.))
        .text_color(p.dim)
        .child(text)
}
fn preference_row(p: Palette, divider: bool) -> Div {
    div()
        .flex()
        .items_center()
        .w_full()
        .flex_none()
        .gap(px(12.))
        .min_h(px(54.))
        .py(px(11.))
        .when(divider, |d| d.border_t_1().border_color(p.divider))
}
fn section_title(label: &'static str, p: Palette) -> Div {
    div()
        .text_size(px(META))
        .line_height(px(18.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.dim)
        .child(label)
}
fn heading_action(id: &'static str, title: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .tab_index(0)
        .role(Role::Button)
        .aria_label(title)
        .cursor_pointer()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(px(CONTROL))
        .px(px(9.))
        .rounded_md()
        .text_size(px(BODY))
        .text_color(p.active)
        .hover(move |d| d.bg(p.over))
        .focus_visible(move |d| d.bg(p.soft))
        .child(title)
}
// Each half is painted with the same layout. In system mode the palette
// changes at the midpoint, but the lines and the selection stay continuous.
fn sample(dark: bool, left: bool) -> Div {
    let p = Palette::new(dark);
    let mut title = div()
        .h(px(14.))
        .flex()
        .items_center()
        .gap(px(3.))
        .pl(px(6.))
        .bg(p.chrome);
    if left {
        for color in [p.active, p.subtle, p.divider] {
            title = title.child(div().size(px(3.)).rounded_full().bg(color));
        }
    }
    let mut rows = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .pt(px(6.))
        .gap(px(3.))
        .when(left, |d| d.pl(px(4.)))
        .when(!left, |d| d.pr(px(5.)));
    for i in 0..3 {
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .h(px(13.))
                .gap(px(4.))
                .when(i == 0, |d| d.bg(p.soft))
                .when(left, |d| {
                    d.rounded_l_sm()
                        .pl(px(4.))
                        .child(div().size(px(5.)).flex_none().bg(p.active))
                })
                .when(!left, |d| d.rounded_r_sm())
                .child(
                    div()
                        .h(px(3.))
                        .w(relative(if left { 1. } else { [0.52, 0.24, 0.38][i] }))
                        .bg(p.dim)
                        .opacity(0.60),
                ),
        );
    }
    div()
        .flex()
        .flex_col()
        .h_full()
        .flex_1()
        .min_w_0()
        .bg(p.bg)
        .child(title)
        .child(
            div()
                .flex()
                .flex_1()
                .when(left, |d| d.child(div().w(relative(0.46)).bg(p.panel)))
                .child(rows),
        )
}

impl Render for Settings {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let system_page = matches!(self.page, "desktop" | "integration" | "indexing");
        let compact = w.viewport_size().width < px(684.);
        let mut nav = div()
            .id("settings-rail")
            .rounded_l_xl()
            .overflow_y_scroll()
            .w(px(if crate::i18n::tag() == "ja" {
                218.
            } else {
                186.
            }))
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.edge)
            .px(px(9.))
            .child(
                div()
                    .flex_none()
                    .h(px(64.))
                    .pl(px(13.))
                    .flex()
                    .items_center()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t("设置", "Settings")),
            );
        let mut title = "";
        for (key, icon, name) in pages() {
            let active = key == self.page || (self.page == "commands" && key == "integration");
            if active {
                title = name
            }
            let about = key == "about";
            if about {
                nav = nav.child(div().flex_1());
            }
            nav = nav.child(
                div()
                    .id(key)
                    .role(Role::Button)
                    .aria_label(name)
                    .aria_selected(active)
                    .tab_index(0)
                    .relative()
                    .h(px(38.))
                    .mb(px(if about { 12. } else { 4. }))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(if about { 7. } else { 10. }))
                    .pl(px(13.))
                    .rounded_md()
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .focus_visible(move |d| d.border_color(p.active))
                    .text_size(px(BODY))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(p.soft)
                            .text_color(p.active)
                            .font_weight(FontWeight::MEDIUM)
                            .child(
                                div()
                                    .absolute()
                                    .left(px(2.))
                                    .top(px(9.))
                                    .w(px(3.))
                                    .h(px(18.))
                                    .rounded_full()
                                    .bg(p.active),
                            )
                    })
                    .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                    .child(glyph(icon).w(px(16.)).flex_none().text_color(if active {
                        p.active
                    } else {
                        p.subtle
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(BODY))
                            .line_height(px(17.))
                            .child(name),
                    )
                    .when(about, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
                                .font_weight(FontWeight::NORMAL)
                                .flex_none()
                                .text_color(p.dim)
                                .child(env!("CARGO_PKG_VERSION")),
                        )
                    })
                    .on_click(cx.listener(move |s, _, w, cx| s.change_page(key, w, cx))),
            );
        }
        let welcome = self.page == "welcome";
        if welcome {
            title = t("欢迎使用青屿", "Welcome to FileSkiff");
        }
        if self.page == "commands" {
            title = t("命令帮助", "Command help");
        }
        let head = div()
            .h(px(64.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(24.))
            .pr_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(self.page == "general", |d| {
                d.child(
                    heading_action("replay-setup", t("新手向导", "Setup guide"), p)
                        .on_click(cx.listener(|s, _, w, cx| s.show_welcome(false, w, cx))),
                )
            })
            .when(self.page == "integration", |d| {
                let label = t("命令帮助", "Command help");
                let help = if compact {
                    icon_button("show-commands", "\u{e897}", p)
                        .role(Role::Button)
                        .aria_label(label)
                        .tab_index(0)
                        .focus_visible(move |d| d.bg(p.soft).text_color(p.active))
                        .tooltip(super::view::hint(label, ""))
                } else {
                    heading_action("show-commands", label, p)
                };
                d.child(help.on_click(cx.listener(|s, _, w, cx| s.change_page("commands", w, cx))))
            })
            .when(system_page, |d| {
                let label = t("刷新状态", "Refresh status");
                let enabled = self.system.read(cx).can_refresh();
                d.child(
                    super::view::command_icon("system-refresh", "\u{e72c}", p, enabled, false)
                        .role(Role::Button)
                        .aria_label(label)
                        .tooltip(super::view::hint(label, ""))
                        .when(enabled, |d| {
                            d.tab_index(0)
                                .focus_visible(move |d| d.bg(p.soft).text_color(p.active))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.system.update(cx, |v, cx| v.refresh(cx))
                                }))
                        }),
                )
            })
            .when(self.busy(cx) && !system_page, |d| {
                d.child(
                    div()
                        .text_size(px(META))
                        .text_color(p.active)
                        .child(t("正在更新…", "Updating…")),
                )
            })
            .child(
                icon_button("close-settings", "\u{e711}", p)
                    .tooltip(super::view::hint(t("关闭设置", "Close settings"), "Esc"))
                    .on_click(cx.listener(|s, _, _, cx| s.close(cx))),
            );
        let mut page = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(head);
        if !self.error.is_empty() {
            page = page.child(
                div()
                    .mx(px(24.))
                    .mb_2()
                    .text_size(px(BODY))
                    .text_color(p.danger)
                    .child(self.error.clone()),
            );
        }
        if self.page == "shortcuts" || self.page == "commands" {
            page = page.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .px(px(24.))
                    .pb_4()
                    .child(if self.page == "commands" {
                        self.commands.clone().into_any_element()
                    } else {
                        self.shortcuts.clone().into_any_element()
                    }),
            );
        } else {
            let body = match self.page {
                "general" => self.general(p, cx).into_any_element(),
                "maintenance" => self.maintenance(p, cx).into_any_element(),
                "welcome" => self.wizard(p, cx).into_any_element(),
                "files" => self.files(p, cx).into_any_element(),
                "about" => self.about.clone().into_any_element(),
                _ => self.system.clone().into_any_element(),
            };
            page = page.child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        div()
                            .id("settings-body")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|s, _, _, cx| {
                                if s.choices.dismiss() {
                                    cx.notify();
                                }
                            }))
                            .child(div().px(px(24.)).pb_5().child(body)),
                    )
                    .vertical_scrollbar(&self.scroll),
            );
        }
        div()
            .tab_group()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(Palette::new(true).panel.opacity(0.56))
            .child(
                div()
                    .flex()
                    .overflow_hidden()
                    .w(px(if welcome { 700. } else { 850. }))
                    .max_w(relative(0.97))
                    .h(px(if welcome { 650. } else { 620. }))
                    .max_h(relative(0.96))
                    .rounded_xl()
                    .border_1()
                    .border_color(p.edge)
                    .bg(p.bg)
                    .shadow_lg()
                    .text_size(px(BODY))
                    .line_height(px(LINE))
                    .text_color(p.ink)
                    .when(!welcome, |d| d.child(nav))
                    .child(page.when(welcome, |d| d.child(self.welcome_buttons(p, cx)))),
            )
            .children(self.choice_popup(p, cx))
            .focus_trap("native-settings", &self.focus)
    }
}

#[cfg(test)]
mod tests {
    use super::{Options, edit, json};
    #[test]
    fn fresh_profile_defaults_and_invalid_theme() {
        let o = Options::read(&json!({"theme":"#","language":"?"}));
        assert!(o.extensions && o.tips && !o.hidden && !o.protected && o.follows_system());
        assert_eq!(o.language, "system");
        assert!(!Options::read(&json!({"showExtensions":false})).extensions);
    }

    #[test]
    fn startup_window_defaults_to_remember() {
        for prefs in [
            json!({}),
            json!({"startupWindow":"unknown"}),
            json!({"startupWindow":false}),
        ] {
            assert_eq!(Options::read(&prefs).startup_window, "remember");
        }
    }

    #[test]
    fn startup_window_changes_preserve_tab_preferences_and_session() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().to_owned();
        let settings = profile.join("settings.json");
        let mut expected = json!({
            "prefs": {"restoreTabs": false, "theme": "dark"},
            "tabs": [{"left": {"path": profile}}],
            "active": 0,
            "favorites": []
        });
        std::fs::write(&settings, serde_json::to_vec(&expected).unwrap()).unwrap();
        for key in ["maximized", "centered", "remember"] {
            let opts = edit(profile.clone(), &[], Some(("startupWindow", json!(key)))).unwrap();
            assert_eq!(opts.startup_window, key);
            assert!(!opts.restore);
            expected["prefs"]["startupWindow"] = json!(key);
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
            assert_eq!(saved, expected);
        }
    }
}
