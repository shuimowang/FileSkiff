//! Modal preferences for the native workspace. Read the shared profile on
//! entry and apply only committed changes, including edits made by another
//! window. Never replace its saved tabs or background registrations.
use super::{
    system_settings::SystemSettings,
    view::{Palette, glyph, icon_button},
    *,
};
use gpui_component::{
    Disableable,
    radio::{Radio, RadioGroup},
    switch::Switch,
    tooltip::Tooltip,
};
mod about;
mod commands;
mod maintenance;
mod shortcuts;
mod welcome;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Options {
    pub(super) extensions: bool,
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
            extensions: p["showExtensions"] != false,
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
        saved["initial"] = true.into();
        prefs.note(1, &saved);
        saved.as_object_mut().unwrap().remove("initial");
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
pub(super) struct Settings {
    storage: PathBuf,
    roots: Vec<String>,
    options: Options,
    focus: FocusHandle,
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
}
fn pages() -> [(&'static str, &'static str, &'static str); 7] {
    [
        ("general", "\u{e713}", t("常规", "General")),
        ("files", "\u{e8b7}", t("文件与预览", "Files & preview")),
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
    pub(super) fn new(session: &Session, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let dark = session.dark;
        let storage = session.storage.clone();
        let roots = session.roots.clone();
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let system = cx.new(|cx| SystemSettings::new(storage.clone(), roots.clone(), dark, w, cx));
        // Defer an Esc pressed while a system write is finishing.
        cx.observe(&system, |s, _, cx| {
            if s.close_pending && !s.busy(cx) {
                s.close(cx)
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
            page: "general",
            dark,
            shortcuts: cx.new(|cx| shortcuts::Shortcuts::new(w, cx)),
            about,
            maintenance: maintenance::Maintenance::new(),
            wizard: welcome::Wizard::default(),
            commands: cx.new(|cx| commands::Commands::new(w, cx)),
            pending: false,
            close_pending: false,
            error: String::new(),
            scroll: ScrollHandle::new(),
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
    pub(super) fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key == "escape" || k.key == "f10" || (k.key == "," && k.modifiers.control) {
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
            "shortcuts" => self
                .shortcuts
                .update(cx, |s, cx| s.select(self.dark, w, cx)),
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
                            s.dark = new.dark(cx);
                            crate::i18n::select(new.language);
                            s.options = new.clone();
                            s.update_page(w, cx);
                            cx.emit(Event::Changed(new));
                        }
                    }
                    Err(e) => {
                        s.error = e;
                        s.close_pending = false;
                    }
                }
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
        div()
            .flex()
            .items_center()
            .gap_3()
            .p_4()
            .border_b_1()
            .border_color(p.edge)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .child(div().text_size(px(12.5)).text_color(p.dim).child(detail)),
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
            .gap_3()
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
                        "showTips",
                        o.tips,
                        t("显示悬停提示", "Show tooltips"),
                        t(
                            "鼠标停在项目上时查看完整路径。",
                            "Hover over an item to see its full path.",
                        ),
                        p,
                        cx,
                    )),
            )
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

    fn startup_window(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let choices = [
            (
                "remember",
                t("记住上次的窗口状态", "Remember last window state"),
            ),
            ("maximized", t("最大化", "Maximized")),
            ("centered", t("默认大小并居中", "Default size, centered")),
        ];
        let selected = choices
            .iter()
            .position(|(key, _)| *key == self.options.startup_window);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(p.edge)
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("启动时的窗口状态", "Window state on startup")),
            )
            .child(
                RadioGroup::horizontal("startupWindow")
                    .flex_none()
                    .w_full()
                    .selected_index(selected)
                    .disabled(self.pending)
                    .children(choices.map(|(key, label)| {
                        Radio::new(key).label(label).py_1().text_color(
                            if key == self.options.startup_window {
                                p.active
                            } else {
                                p.ink
                            },
                        )
                    }))
                    .on_change(cx.listener(move |s, index: &usize, w, cx| {
                        if let Some((key, _)) = choices.get(*index) {
                            s.request(Some(("startupWindow", json!(key))), w, cx)
                        }
                    })),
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
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .child(
                        div()
                            .h(px(83.))
                            .w_full()
                            .flex()
                            .justify_center()
                            .items_end()
                            .overflow_hidden()
                            .rounded_lg()
                            .border_2()
                            .border_color(if active { p.active } else { p.edge })
                            .bg(if key == "light" {
                                rgb(0xe4eeee)
                            } else {
                                rgb(0x32414e)
                            })
                            .child(
                                div()
                                    .flex()
                                    .w(relative(0.82))
                                    .h(relative(0.82))
                                    .rounded_t_md()
                                    .overflow_hidden()
                                    .child(sample(key == "dark", true))
                                    .child(sample(key != "light", false)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_size(px(13.))
                            .text_color(if active { p.active } else { p.dim })
                            .when(active, |d| d.child(glyph("\u{e73e}")))
                            .child(title),
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !active {
                            s.request(Some(("theme", json!(key))), w, cx)
                        }
                    })),
            );
        }
        let mut languages = div().flex().flex_wrap().gap_1();
        for (index, (key, title)) in [
            ("system", t("跟随系统", "System")),
            ("zh-CN", "简体中文"),
            ("zh-TW", "繁體中文"),
            ("en", "English"),
            ("ja", "日本語"),
            ("ko", "한국어"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = key == self.options.language;
            languages = languages.child(
                div()
                    .id(("lang", index))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(if active { p.active } else { p.ink })
                    .when(active, |d| d.bg(p.soft).font_weight(FontWeight::SEMIBOLD))
                    .hover(move |d| d.bg(p.over))
                    .child(title)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !active {
                            s.request(Some(("language", json!(key))), w, cx)
                        }
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("外观", "Appearance")),
            )
            .child(choices)
            .child(
                card(p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .p_4()
                            .border_b_1()
                            .border_color(p.edge)
                            .child(div().flex_none().child(t("语言", "Language")))
                            .child(languages),
                    )
                    .when(self.page != "welcome", |d| {
                        d.child(self.startup_window(p, cx)).child(self.switch(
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
                    }),
            )
            .when(self.page != "welcome", |d| d.child(self.system.clone()))
    }
}
fn card(p: Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .bg(p.panel)
        .border_1()
        .border_b_0()
        .border_color(p.edge)
        .rounded_lg()
        .overflow_hidden()
}
fn sample(dark: bool, rail: bool) -> Div {
    let p = Palette::new(dark);
    let mut side = div()
        .h_full()
        .flex_1()
        .pt_2()
        .flex()
        .flex_col()
        .bg(p.bg)
        .child(
            div()
                .h(px(3.))
                .mb_2()
                .when(rail, |d| d.ml_2().w(px(14.)).rounded_sm().bg(p.dim)),
        );
    for i in 0..3 {
        side = side.child(
            div()
                .h(px(14.))
                .flex()
                .items_center()
                .gap_1()
                .when(i == 0, |d| d.bg(p.soft))
                .when(rail, |d| {
                    d.child(div().w(px(18.)).h_full().bg(p.panel))
                        .child(div().size(px(5.)).bg(p.active))
                })
                .child(
                    div()
                        .w(relative(if rail { 0.5 } else { 0.3 }))
                        .h(px(3.))
                        .bg(p.dim)
                        .opacity(0.55),
                ),
        );
    }
    side
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.dark);
        let mut nav = div()
            .w(px(180.))
            .flex_none()
            .flex()
            .flex_col()
            .bg(p.panel)
            .border_r_1()
            .border_color(p.edge)
            .px_2()
            .child(
                div()
                    .h(px(64.))
                    .pl_3()
                    .flex()
                    .items_center()
                    .text_size(px(19.))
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
                    .h(px(41.))
                    .mb(px(if about { 12. } else { 2. }))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_2()
                    .rounded_md()
                    .text_size(px(13.))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(p.soft)
                            .text_color(p.active)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .hover(move |d| d.bg(if active { p.soft } else { p.over }))
                    .child(glyph(icon))
                    .child(name)
                    .when(about, |d| {
                        d.child(
                            div()
                                .text_size(px(10.))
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
            .pl(px(22.))
            .pr_4()
            .child(
                div()
                    .flex_1()
                    .text_size(px(18.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(self.page == "general", |d| {
                d.child(
                    super::view::action("replay-setup", t("新手向导", "Setup guide"), p, false)
                        .on_click(cx.listener(|s, _, w, cx| s.show_welcome(w, cx))),
                )
            })
            .when(self.page == "integration", |d| {
                d.child(
                    super::view::action("show-commands", t("命令帮助", "Command help"), p, false)
                        .on_click(cx.listener(|s, _, w, cx| s.change_page("commands", w, cx))),
                )
            })
            .when(self.busy(cx), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(p.active)
                        .child(t("正在更新…", "Updating…")),
                )
            })
            .child(
                icon_button("close-settings", "\u{e711}", p)
                    .tooltip(|w, cx| {
                        Tooltip::new(t("关闭设置  Esc", "Close settings  Esc")).build(w, cx)
                    })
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
                    .mx_5()
                    .mb_2()
                    .text_size(px(13.))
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
                    .px_5()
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
                            .child(div().px(px(22.)).pb_5().child(body)),
                    )
                    .child(
                        gpui_component::scroll::Scrollbar::vertical(&self.scroll)
                            .viewport_from_layout(),
                    ),
            );
        }
        div()
            .id("native-settings")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x040b167d))
            .child(
                div()
                    .flex()
                    .overflow_hidden()
                    .w(px(if welcome { 700. } else { 896. }))
                    .max_w(relative(0.97))
                    .h(px(596.))
                    .max_h(relative(0.96))
                    .rounded_xl()
                    .border_1()
                    .border_color(p.edge)
                    .bg(p.bg)
                    .shadow_lg()
                    .text_size(px(14.))
                    .text_color(p.ink)
                    .when(!welcome, |d| d.child(nav))
                    .child(page.when(welcome, |d| d.child(self.welcome_buttons(p, cx)))),
            )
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
