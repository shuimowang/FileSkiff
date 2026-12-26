//! Non-blocking clients of the tray's monitor and the per-window LAN service.
//! Closing the sheet releases its polling task, never the resident or the job.
mod compare;
mod phone;
mod rules;
mod transfer;
use super::{
    appearance::{BODY, LINE, META},
    view::{Palette, action, bytes, field as input_field, glyph, icon_button},
    *,
};
use gpui_component::{Disableable, scroll::Scrollbar};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) struct Close;
impl EventEmitter<Close> for Panel {}
static LAN: OnceLock<Arc<crate::lan::Service>> = OnceLock::new();
pub(super) fn shutdown() {
    if let Some(service) = LAN.get() {
        service.shutdown();
    }
}
pub(super) fn active() -> bool {
    LAN.get().is_some_and(|l| l.is_active())
}
fn lan() -> &'static crate::lan::Service {
    LAN.get_or_init(Default::default)
}
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Rules,
    History,
    Edit,
    Send,
    Receive,
    Phone,
    Setup,
    Compare,
}
#[derive(Clone, Copy, PartialEq)]
enum Op {
    Monitor,
    Lan,
    Nearby,
    Phone,
    Save,
    Load,
    Folder,
}
impl Page {
    fn watch(self) -> bool {
        matches!(self, Self::Rules | Self::History | Self::Edit)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Rules => t("监控规则", "Rules"),
            Self::History => t("变化记录", "Activity"),
            Self::Edit => t("编辑规则", "Edit rule"),
            Self::Send => t("发送到电脑", "Send to PC"),
            Self::Receive => t("电脑接收", "Receive on PC"),
            Self::Phone => t("手机互传", "Phone"),
            Self::Compare => t("目录比较", "Compare folders"),
            Self::Setup => t("设置手机互传", "Set up phone transfers"),
        }
    }
}
pub(super) struct Panel {
    session: Session,
    page: Page,
    focus: FocusHandle,
    scroll: ScrollHandle,
    files: Vec<Row>,
    folder: String,
    path: Entity<InputState>,
    address: Entity<InputState>,
    pin: Entity<InputState>,
    rule_path: Entity<InputState>,
    action_id: Entity<InputState>,
    phone_id: [Entity<InputState>; 2],
    rule: Value,
    rule_origin: Page,
    open_monitor_editor: bool,
    activity_filter: u64,
    activity_scroll: UniformListScrollHandle,
    rules: Value,
    status: Value,
    routes: Value,
    draft: Value,
    peers: Value,
    prompt: Option<String>,
    error: String,
    hint: String,
    pending: bool,
    polling: bool,
    comparison: compare::Comparison,
    generation: u64,
}
fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}
fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn value(field: &Entity<InputState>, cx: &App) -> String {
    field.read(cx).value().trim().to_owned()
}
fn set(field: &Entity<InputState>, s: &str, w: &mut Window, cx: &mut Context<Panel>) {
    field.update(cx, |f, cx| f.set_value(s.to_owned(), w, cx))
}
fn field(w: &mut Window, cx: &mut Context<Panel>, label: &'static str) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).placeholder(label))
}
fn col() -> Div {
    div().flex().flex_col().gap_3().min_w_0()
}
fn line() -> Div {
    div().flex().items_center().gap_2().min_w_0()
}
fn note(s: impl Into<SharedString>, p: Palette) -> Div {
    div()
        .text_size(px(META))
        .line_height(px(18.))
        .text_color(p.dim)
        .child(s.into())
}
fn caption(s: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(s.into())
}
fn card(p: Palette) -> Div {
    col()
        .p_4()
        .rounded(px(9.))
        .bg(p.group)
        .border_1()
        .border_color(p.edge)
}
fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: Palette,
    on: bool,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .justify_center()
        .h(px(31.))
        .px_3()
        .rounded_md()
        .cursor_pointer()
        .text_size(px(BODY))
        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
        .flex_shrink_0()
        .bg(if on { p.soft } else { p.field })
        .text_color(if on { p.active } else { p.ink })
        .hover(move |d| d.bg(if on { p.selected } else { p.over }))
        .focus_visible(move |d| d.bg(p.selected).text_color(p.active))
        .child(label)
}
fn input(field: &Entity<InputState>, name: &'static str, p: Palette) -> Div {
    col()
        .gap_1()
        .flex_1()
        .child(note(name, p))
        .child(input_field(Input::new(field), p))
}
fn pick_folder(storage: &Session, hint: &str) -> Result<Value, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.args(["--pick-folder", "--json", "--no-dialog"]);
    if Path::new(hint).is_dir() {
        cmd.args(["--initial-dir", hint]);
    }
    for root in &storage.roots {
        cmd.args(["--index-root", root]);
    }
    let output = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let data: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    if data["cancelled"] == true {
        return Ok(Value::Null);
    }
    if data["ok"] != true {
        return Err(string(&data, "message").to_owned());
    }
    Ok(data["paths"][0].clone())
}
impl Panel {
    pub(super) fn request_monitor_editor(&mut self) {
        // Wait for the initial monitor status. A rejected or offline
        // configuration must report its error before an editor can submit.
        self.open_monitor_editor = true;
    }

    pub(super) fn new(
        pane: Entity<Browser>,
        monitor: bool,
        other: Option<(String, bool)>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let b = pane.read(cx);
        let session = b.session.clone();
        let files = b
            .selected
            .iter()
            .filter_map(|i| b.rows.get(*i).cloned())
            .collect::<Vec<_>>();
        let folder = if files.len() == 1 && files[0].dir {
            files[0].path.clone()
        } else {
            session.path.clone()
        };
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        let comparison = compare::Comparison::new(&session.path, other, w, cx);
        let mut panel = Self {
            comparison,
            rule_origin: Page::History,
            open_monitor_editor: false,
            activity_filter: 0,
            activity_scroll: UniformListScrollHandle::new(),
            page: if monitor {
                Page::History
            } else if files.is_empty() {
                Page::Receive
            } else {
                Page::Send
            },
            folder,
            session,
            files,
            focus,
            scroll: ScrollHandle::new(),
            path: field(w, cx, t("选择接收目录", "Choose a destination")),
            address: field(w, cx, t("IP 地址:端口", "IP address:port")),
            pin: field(w, cx, t("6 位数字", "6 digits")),
            rule_path: field(
                w,
                cx,
                t("请输入监控文件夹。", "Enter the folder to monitor."),
            ),
            action_id: field(w, cx, t("动作 ID 或分享 ID", "Action ID or share ID")),
            phone_id: std::array::from_fn(|_| {
                field(
                    w,
                    cx,
                    t(
                        "本地动作 GUID、分享 GUID 或 Quicker 分享链接",
                        "Local GUID, share GUID or Quicker share link",
                    ),
                )
            }),
            rule: Value::Null,
            rules: Value::Null,
            status: Value::Null,
            routes: Value::Null,
            draft: Value::Null,
            peers: Value::Null,
            prompt: None,
            error: String::new(),
            hint: String::new(),
            pending: false,
            polling: false,
            generation: 0,
        };
        panel.submit(
            if monitor { Op::Monitor } else { Op::Lan },
            json!({"action":"status"}),
            false,
            w,
            cx,
        );
        cx.spawn_in(w, async move |this, cx| {
            let mut next = Duration::from_millis(500);
            loop {
                cx.background_executor().timer(next).await;
                let Ok(interval) = this.update_in(cx, |s, w, cx| {
                    let watch = s.page.watch();
                    if !s.pending && !s.polling && s.prompt.is_none() {
                        if watch && s.page != Page::Edit {
                            s.submit(
                                Op::Monitor,
                                json!({"action":"status","version":s.rules["version"]}),
                                true,
                                w,
                                cx,
                            )
                        } else if !watch && s.in_progress() {
                            s.submit(Op::Lan, json!({"action":"status"}), true, w, cx)
                        }
                    }
                    Duration::from_millis(if s.page == Page::History {
                        // Version-only replies when nothing changed. Follow the live
                        // log while visible without keeping a timer on closed panels.
                        500
                    } else if watch {
                        1300
                    } else if s.in_progress() {
                        350
                    } else {
                        1800
                    })
                }) else {
                    break;
                };
                next = interval;
            }
        })
        .detach();
        panel
    }
    pub(super) fn busy(&self) -> bool {
        self.pending
    }
    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.pending {
            cx.emit(Close);
        }
    }
    pub(super) fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        if matches!(self.page, Page::History | Page::Rules)
            && e.keystroke.key == "tab"
            && e.keystroke.modifiers.control
        {
            if !e.is_held {
                self.change(
                    if self.page == Page::History {
                        Page::Rules
                    } else {
                        Page::History
                    },
                    cx,
                );
            }
            cx.stop_propagation();
            return;
        }
        if e.keystroke.key == "escape" {
            if self.page == Page::Compare && self.comparison_escape(e, cx) {
                cx.stop_propagation();
                return;
            }
            if !self.pending && !e.is_held {
                if self.prompt.take().is_some() {
                    cx.notify()
                } else if self.page == Page::Edit || self.page == Page::Setup {
                    self.change(
                        if self.page == Page::Edit {
                            self.rule_origin
                        } else {
                            Page::Phone
                        },
                        cx,
                    )
                } else {
                    self.close(cx)
                }
            }
            cx.stop_propagation()
        }
    }
    fn change(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        if self.page == Page::Compare && page != Page::Compare {
            self.comparison.release()
        }
        self.page = page;
        self.error.clear();
        self.hint.clear();
        self.prompt = None;
        self.scroll = ScrollHandle::new();
        cx.notify()
    }
    fn fail(&mut self, error: impl Into<String>, cx: &mut Context<Self>) {
        self.error = error.into();
        self.hint.clear();
        cx.notify()
    }
    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.hint = t("已复制", "Copied").into();
        self.error.clear();
        cx.notify()
    }
    fn submit(&mut self, op: Op, args: Value, poll: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.pending {
            return;
        }
        self.polling = poll;
        self.pending = !poll;
        if !poll {
            self.hint.clear();
            self.error.clear();
            self.prompt = None;
            cx.notify()
        }
        self.generation += 1;
        let generation = self.generation;
        let session = self.session.clone();
        let reset = args["action"] == "reset";
        let operation = cx.background_executor().spawn(async move {
            match op {
                Op::Monitor => rules::request(&session, args),
                Op::Load | Op::Save => {
                    phone::profiles(&session, if op == Op::Save { Some(args) } else { None })
                }
                Op::Folder => pick_folder(&session, string(&args, "folder")),
                Op::Nearby | Op::Lan | Op::Phone => lan().request(&args),
            }
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = operation.await;
            let _ = this.update_in(cx, |s, w, cx| {
                if generation != s.generation {
                    return;
                }
                s.pending = false;
                s.polling = false;
                let data = match result {
                    Ok(d) => d,
                    Err(e) => return s.fail(e, cx),
                };
                match op {
                    Op::Monitor => {
                        if !data["rules"].is_array() {
                            return;
                        }
                        if poll && s.rules == data {
                            return;
                        }
                        if array(&data, "events").is_empty() {
                            s.activity_filter = 0;
                            s.activity_scroll = UniformListScrollHandle::new();
                        }
                        s.rules = data;
                        if !poll
                            && std::mem::take(&mut s.open_monitor_editor)
                            && s.page == Page::History
                        {
                            s.edit_rule(None, w, cx);
                        } else if !poll && s.page == Page::Edit {
                            s.change(s.rule_origin, cx)
                        }
                    }
                    Op::Lan => {
                        if data["phase"] == "idle" && value(&s.path, cx).is_empty() {
                            let dest = if s.session.roots.is_empty() {
                                string(&data, "folder")
                            } else {
                                &s.session.path
                            };
                            set(&s.path, dest, w, cx);
                        }
                        if reset {
                            set(&s.pin, "", w, cx)
                        }
                        if s.status["phase"] != data["phase"] {
                            s.scroll = ScrollHandle::new();
                        }
                        s.status = data;
                    }
                    Op::Phone => {
                        s.hint = if data.is_null() {
                            String::new()
                        } else {
                            t(
                                "已交给所选动作，请在动作中确认传输结果。",
                                "Check the transfer result in the selected action.",
                            )
                            .into()
                        };
                    }
                    Op::Nearby => s.peers = data,
                    Op::Load | Op::Save => {
                        s.routes = data;
                        if op == Op::Save {
                            s.change(Page::Phone, cx);
                            s.hint = t("已保存", "Saved").into()
                        }
                    }
                    Op::Folder => {
                        if let Some(path) = data.as_str() {
                            let field = if s.page == Page::Edit {
                                &s.rule_path
                            } else {
                                &s.path
                            };
                            set(field, path, w, cx);
                        }
                    }
                }
                cx.notify()
            });
        })
        .detach()
    }
    fn destination(
        &self,
        field: &Entity<InputState>,
        title: &'static str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let field = field.clone();
        line()
            .child(input(&field, title, p))
            .child(
                button("use-here", t("当前目录", "Current folder"), p, false).on_click(
                    cx.listener({
                        let input = field.clone();
                        move |s, _, w, cx| {
                            if !s.pending {
                                set(&input, &s.session.path, w, cx)
                            }
                        }
                    }),
                ),
            )
            .child(
                button("browse", t("浏览…", "Browse…"), p, false).on_click(cx.listener(
                    move |s, _, w, cx| {
                        s.submit(Op::Folder, json!({"folder":value(&field,cx)}), false, w, cx)
                    },
                )),
            )
    }
}
impl Render for Panel {
    fn render(&mut self, _w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(self.session.dark);
        let monitor = self.page.watch();
        let comparing = self.page == Page::Compare;
        let title = if comparing {
            Page::Compare.label()
        } else if monitor {
            t("文件夹监控", "Folder monitor")
        } else {
            t("局域网互传", "LAN transfer")
        };
        let header = line()
            .px_5()
            .h(px(57.))
            .flex_shrink_0()
            .child(
                glyph(if monitor {
                    "\u{e9d9}"
                } else if comparing {
                    "\u{e8ab}"
                } else {
                    "\u{e968}"
                })
                .text_color(p.subtle),
            )
            .child(
                caption(title)
                    .text_size(px(18.))
                    .line_height(px(26.))
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(div().flex_1())
            .when(!monitor, |d| {
                d.child(
                    note(string(&self.status, "name").to_owned(), p)
                        .min_w_0()
                        .truncate(),
                )
            })
            .child(
                icon_button("close-service", "\u{e711}", p)
                    .tooltip(crate::native_picker::view::hint(
                        t("关闭", "Close"),
                        if self.pending
                            || self.prompt.is_some()
                            || matches!(self.page, Page::Edit | Page::Setup)
                            || (comparing && self.comparison.in_review())
                        {
                            ""
                        } else {
                            "Esc"
                        },
                    ))
                    .on_click(cx.listener(|s, _, _, cx| s.close(cx))),
            );
        let live = !monitor && !self.status.is_null() && self.status["phase"] != "idle";
        let mut shell = col()
            .gap_0()
            .w(px(if comparing { 960. } else { 774. }))
            .h(px(if comparing { 658. } else { 576. }))
            .max_w(relative(0.97))
            .max_h(relative(0.95))
            .bg(p.bg)
            .border_1()
            .border_color(p.edge)
            .rounded_xl()
            .shadow_lg()
            .overflow_hidden()
            .text_size(px(BODY))
            .line_height(px(LINE))
            .text_color(p.ink)
            .child(header);
        if !live && !matches!(self.page, Page::Edit | Page::Setup) {
            let pages: &[Page] = if monitor {
                &[Page::History, Page::Rules]
            } else {
                &[Page::Send, Page::Receive, Page::Phone, Page::Compare]
            };
            let mut tabs = line()
                .px_5()
                .pb_3()
                .border_b_1()
                .border_color(p.divider)
                .flex_shrink_0();
            for (index, &page) in pages.iter().enumerate() {
                tabs = tabs.child(
                    button(("service", index), page.label(), p, page == self.page)
                        .aria_selected(page == self.page)
                        .when(page != self.page, |b| b.bg(p.bg).text_color(p.dim))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.pending {
                                return;
                            }
                            s.focus.focus(w, cx);
                            s.change(page, cx);
                            if page == Page::Phone {
                                s.submit(Op::Load, Value::Null, false, w, cx)
                            }
                        })),
                );
            }
            if monitor && !array(&self.rules, "rules").is_empty() {
                let active = self.rules["active"].as_u64().unwrap_or_default();
                let total = array(&self.rules, "rules").len();
                let status = if !string(&self.rules, "problem").is_empty() {
                    t("不可用", "Unavailable")
                } else if self.rules["paused"] == true
                    || array(&self.rules, "rules")
                        .iter()
                        .all(|rule| rule["enabled"] != true)
                {
                    t("已暂停", "Paused")
                } else if active == 0 {
                    array(&self.rules, "rules")
                        .iter()
                        .find(|rule| rule["enabled"] == true)
                        .and_then(|rule| rule["state"].as_str())
                        .unwrap_or_else(|| t("正在连接", "Connecting"))
                } else {
                    t("监控中", "Monitoring")
                };
                tabs = tabs.child(div().flex_1()).child(
                    line()
                        .id("monitor-status")
                        .tooltip(view::hint(
                            t(
                                "关闭窗口后继续监控，从托盘退出青屿时停止",
                                "Monitoring continues until you quit FileSkiff from the tray",
                            ),
                            "",
                        ))
                        .child(div().size(px(7.)).rounded_full().bg(if active > 0 {
                            p.active
                        } else {
                            p.subtle
                        }))
                        .child(note(format!("{status}  {active} / {total}"), p)),
                );
            }
            shell = shell.child(tabs);
        }
        let (body, actions) = if live {
            self.progress(p, cx)
        } else {
            match self.page {
                Page::Compare => self.compare_view(p, cx),
                Page::Edit => self.edit_form(p, cx),
                Page::Rules | Page::History => self.monitor_view(p, cx),
                Page::Send | Page::Receive => self.lan_view(p, cx),
                Page::Phone | Page::Setup => self.phone_view(p, cx),
            }
        };
        let status = if !self.error.is_empty() {
            self.error.clone()
        } else if self.pending {
            t("正在处理…", "Working…").into()
        } else {
            self.hint.clone()
        };
        let footer = line()
            .px_5()
            .py_3()
            .border_t_1()
            .border_color(p.divider)
            .bg(p.chrome)
            .rounded_b_xl()
            .flex_shrink_0()
            .child(
                note(status, p)
                    .text_color(if self.error.is_empty() {
                        p.dim
                    } else {
                        p.danger
                    })
                    .flex_1()
                    .min_w_0(),
            )
            .child(actions.when(self.pending && !comparing, |d| d.opacity(0.5)));
        let content = if self.page == Page::History {
            // The activity list owns its scroll area. Filters stay in view.
            body.flex_1().min_h_0().px_5().py_3()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .id("service-body")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .child(body.p_5()),
                )
                .child(Scrollbar::vertical(&self.scroll).viewport_from_layout())
        };
        shell = shell.child(content).child(footer);
        div()
            .id("native-service")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .flex()
            .items_center()
            .justify_center()
            .bg(Palette::new(true).panel.opacity(0.56))
            .child(shell)
    }
}
