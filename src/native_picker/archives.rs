//! A native modal around the existing archive engine. It freezes the original
//! selection, binds extraction to the listed archive stamp and never replaces
//! an existing file. Only the engine reads or writes archives and passwords.
use super::{
    appearance::{BODY, LINE, META},
    view::{Palette, action, bytes, field, glyph, icon_button},
    *,
};
use crate::archive::{self, Extraction, Format};
use std::sync::atomic::{AtomicU64, Ordering};
mod browse;
mod panel;

#[derive(Clone, Copy, PartialEq)]
enum TaskKind {
    List,
    Verify,
    Create,
    Extract,
    Forget,
}
impl TaskKind {
    fn command(self) -> &'static str {
        match self {
            Self::List => "archive_list",
            Self::Verify => "archive_unlock",
            Self::Create => "archive_create",
            Self::Extract => "archive_extract",
            Self::Forget => "archive_forget",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::List => t("正在读取压缩包…", "Reading archive…"),
            Self::Verify => t("正在验证密码…", "Verifying password…"),
            Self::Create => t("正在压缩…", "Compressing…"),
            Self::Extract => t("正在解压…", "Extracting…"),
            Self::Forget => t("正在移除密码记录…", "Removing saved password…"),
        }
    }
}

struct Member {
    id: u64,
    path: String,
    folder: bool,
    bytes: u64,
    encrypted: bool,
}

struct Draft {
    listing: browse::Listing,
    paths: Vec<String>,
    shelf: Option<Value>,
    extract: bool,
    layout: Extraction,
    choose_app: bool,
    seven: bool,
    separate: bool,
    locked: bool,
    saved: bool,
    remember: bool,
    stamp: Option<String>,
    entries: Arc<Vec<Member>>,
    selected: BTreeSet<u64>,
    message: String,
}

struct Job {
    id: String,
    kind: TaskKind,
    stopping: bool,
}

pub(super) struct State {
    filter: Entity<InputState>,
    name: Entity<InputState>,
    folder: Entity<InputState>,
    secret: Entity<InputState>,
    draft: Option<Draft>,
    job: Option<Job>,
}
impl State {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Browser>) -> Self {
        let filter = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("搜索包内文件", "Search archive")));
        cx.subscribe_in(&filter, window, |s, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                s.filter_members(cx);
            }
        })
        .detach();
        let name = cx.new(|cx| InputState::new(window, cx));
        let folder = cx.new(|cx| InputState::new(window, cx));
        let secret = cx.new(|cx| InputState::new(window, cx).masked(true));
        Self {
            filter,
            name,
            folder,
            secret,
            draft: None,
            job: None,
        }
    }
    pub(super) fn modal(&self) -> bool {
        self.draft.is_some()
    }
    pub(super) fn active(&self) -> bool {
        self.job.is_some()
    }
    fn start(&mut self, kind: TaskKind) -> String {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = format!("native-archive-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        self.job = Some(Job {
            id: id.clone(),
            kind,
            stopping: false,
        });
        id
    }
}

fn formatted(name: &str, seven: bool) -> String {
    let ext = if seven { "7z" } else { "zip" };
    let raw = name.trim();
    let base = raw
        .rsplit_once('.')
        .filter(|(_, s)| s.eq_ignore_ascii_case("7z") || s.eq_ignore_ascii_case("zip"))
        .map_or(raw, |(base, _)| base);
    if base.is_empty() {
        String::new()
    } else {
        format!("{base}.{ext}")
    }
}

fn default_name(paths: &[String], folder: bool, destination: &Path) -> String {
    let component = if paths.len() == 1 {
        let path = Path::new(&paths[0]);
        if folder {
            path.file_name()
        } else {
            path.file_stem()
        }
    } else {
        destination.file_name()
    };
    let stem = component
        .and_then(|name| name.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(t("打包文件", "Archive"));
    format!("{stem}.zip")
}

fn output(parent: &Path, name: &str, seven: bool) -> Result<String, String> {
    if !parent.is_absolute() {
        return Err(t("请选择保存目录。", "Choose a destination folder.").into());
    }
    let name = formatted(name, seven);
    if name.is_empty() {
        return Err(t("请输入压缩包文件名。", "Enter an archive file name.").into());
    }
    Ok(files::child_path(parent, &name)?
        .to_string_lossy()
        .into_owned())
}
fn is_password(error: &str) -> bool {
    error.starts_with("ARCHIVE_PASSWORD_REQUIRED:")
        || error.starts_with("ARCHIVE_PASSWORD_INVALID:")
}
fn message(error: &str) -> String {
    if is_password(error) || error.starts_with("ARCHIVE_CANCELLED:") {
        error
            .split_once(':')
            .map_or(error, |(_, s)| s.trim())
            .to_owned()
    } else {
        error.to_owned()
    }
}
fn pack_entries(value: &Value) -> Vec<Member> {
    value["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            Some(Member {
                id: v["id"].as_u64()?,
                path: v["path"].as_str()?.to_owned(),
                folder: v["isDir"] == true,
                encrypted: v["encrypted"] == true,
                bytes: v["size"].as_u64().unwrap_or(0),
            })
        })
        .collect()
}
struct Reply {
    raw: Value,
    entries: Vec<Member>,
    choose_app: bool,
}

impl Browser {
    pub(super) fn shell_archive(
        &mut self,
        action: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.archives.modal() || self.archives.active() {
            return false;
        }
        match action {
            "browse" => self.browse_archive(w, cx),
            "zip" | "7z" => {
                self.archive_start(false, w, cx);
                if action == "7z"
                    && let Some(d) = &mut self.archives.draft
                {
                    d.seven = true;
                    let name = formatted(&self.archives.name.read(cx).value(), true);
                    self.archives
                        .name
                        .update(cx, |i, cx| i.set_value(name, w, cx));
                }
            }
            _ => {
                let Some(layout) = Extraction::parse(action).filter(|l| *l != Extraction::Default)
                else {
                    return false;
                };
                self.archive_start(true, w, cx);
                if let Some(d) = &mut self.archives.draft {
                    d.layout = layout;
                }
            }
        }
        // Opening a request just prepares the dialog. Creation and extraction
        // require an explicit confirmation through the regular archive UI.
        self.archives.modal()
    }

    pub(super) fn can_extract(&self) -> bool {
        self.session.mode == Mode::Browse
            && self.selected.len() == 1
            && self
                .selected
                .first()
                .and_then(|i| self.rows.get(*i))
                .is_some_and(|r| !r.dir && Format::of(Path::new(&r.path)).is_some())
    }

    pub(super) fn archive_start(&mut self, extract: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.mode != Mode::Browse
            || self.archives.modal()
            || self.archives.active()
            || self.ops.active()
            || self.creating
            || self.saving
            || self.busy
            || self.selected.is_empty()
            || extract && !self.can_extract()
        {
            return;
        }
        let paths = self.operation_paths();
        if paths.len() != self.selected.len() {
            return;
        }
        let shelf = (self.source == "shelf").then(|| self.shelf_request());
        let parent = if extract || self.source != "shelf" {
            Path::new(&paths[0])
                .parent()
                .unwrap_or(Path::new(&self.session.path))
        } else {
            Path::new(&self.session.path)
        };
        let default = default_name(
            &paths,
            self.rows[*self.selected.first().unwrap()].dir,
            parent,
        );
        let folder = parent.to_string_lossy().into_owned();
        self.ops.dismiss_menu();
        self.archives
            .folder
            .update(cx, |i, cx| i.set_value(folder, w, cx));
        self.archives
            .name
            .update(cx, |i, cx| i.set_value(default, w, cx));
        self.archives.filter.update(cx, |i, cx| {
            i.set_placeholder(t("搜索包内文件", "Search archive"), w, cx);
            i.set_value("", w, cx);
        });
        self.archives.draft = Some(Draft {
            listing: browse::Listing::default(),
            paths,
            extract,
            layout: Extraction::Default,
            choose_app: true,
            shelf,
            seven: false,
            separate: false,
            locked: false,
            saved: false,
            remember: false,
            stamp: None,
            entries: Arc::default(),
            selected: BTreeSet::new(),
            message: String::new(),
        });
        if extract {
            self.focus.focus(w, cx);
            self.archive_request(TaskKind::List, w, cx);
        } else {
            self.focus_input(&self.archives.name, w, cx);
        }
        cx.notify();
    }

    fn archive_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(job) = self.archives.job.as_mut() {
            if !job.stopping {
                job.stopping = true;
                // This action sets only the job's cancellation flag.
                if let Err(e) = archive::handle(
                    "archive_cancel",
                    &json!({"job":job.id}),
                    &self.session.storage,
                ) {
                    job.stopping = false;
                    if let Some(d) = &mut self.archives.draft {
                        d.message = e;
                    }
                }
            }
        } else {
            self.archives.draft = None;
            self.focus.focus(w, cx);
            // Drop the editor, including its undo history.
            self.archives.secret = cx.new(|cx| InputState::new(w, cx).masked(true));
        }
        cx.notify();
    }
    fn archive_apply(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.archives.draft.as_ref() else {
            return;
        };
        let kind = if !d.extract {
            TaskKind::Create
        } else if d.stamp.is_some() {
            if d.locked && !d.saved {
                TaskKind::Verify
            } else {
                TaskKind::Extract
            }
        } else if d.locked {
            TaskKind::Verify
        } else {
            TaskKind::List
        };
        self.archive_request(kind, w, cx);
    }

    fn archive_args(&self, kind: TaskKind, d: &Draft, cx: &App) -> Result<Value, String> {
        let target = self.archives.folder.read(cx).value();
        let folder = Path::new(target.trim().trim_matches('"'));
        if matches!(kind, TaskKind::Extract | TaskKind::Create) && !folder.is_absolute() {
            return Err(t("请选择保存目录。", "Choose a destination folder.").into());
        }
        let mut args = if kind == TaskKind::Create {
            let mut args = json!({"paths":d.paths,"destination":folder,"separate":d.separate,
                "format":if d.seven{"7z"}else{"zip"}});
            if !d.separate {
                let name = self.archives.name.read(cx).value();
                args["target"] = json!(output(folder, name.as_ref(), d.seven)?);
            }
            args
        } else {
            let mut args = json!({"path":d.paths[0]});
            if let Some(stamp) = &d.stamp {
                args["archiveStamp"] = json!(stamp);
            }
            if d.locked && kind != TaskKind::Forget {
                args["password"] = json!(self.archives.secret.read(cx).value().to_string());
                args["remember"] = json!(d.remember);
            }
            if kind == TaskKind::Extract {
                args["destination"] = json!(folder);
                args["layout"] = json!(d.layout);
                if !d.selected.is_empty() {
                    args["ids"] = json!(d.selected);
                }
            }
            args
        };
        if let Some(snapshot) = &d.shelf {
            args["shelf"] = snapshot.clone();
        }
        Ok(args)
    }
    fn archive_request(&mut self, kind: TaskKind, w: &mut Window, cx: &mut Context<Self>) {
        if self.archives.active() {
            return;
        }
        let Some(d) = self.archives.draft.as_ref() else {
            return;
        };
        let mut args = match self.archive_args(kind, d, cx) {
            Ok(v) => v,
            Err(error) => {
                self.archives.draft.as_mut().unwrap().message = error;
                cx.notify();
                return;
            }
        };
        let home = if self.session.roots.is_empty() {
            crate::get_profile()
        } else {
            self.session.storage.clone()
        };
        // A password error keeps the editable prompt, but the actual disk
        // work belongs to the workspace and outlives this tab.
        let verified_extract =
            kind == TaskKind::Verify && d.stamp.is_some() && !d.listing.unlock_only;
        if matches!(kind, TaskKind::Create | TaskKind::Extract) {
            let Some(center) = self.ops.center.clone() else {
                return;
            };
            let dest = args["destination"].as_str().unwrap_or_default().to_owned();
            let ticket = tasks::Ticket::archive(
                &d.paths,
                dest,
                kind == TaskKind::Extract,
                move |progress| {
                    let _guard = if kind == TaskKind::Extract && args["shelf"].is_object() {
                        Some(crate::shelf::hold(
                            &args,
                            &[args["path"].as_str().unwrap_or_default().to_owned()],
                        )?)
                    } else {
                        None
                    };
                    let raw = archive::monitored(kind.command(), &args, &home, Some(progress))
                        .map_err(|e| message(&e))?;
                    // Only retain as many paths as the task center can reveal.
                    let paths = raw["paths"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .take(2048)
                        .filter_map(|p| p.as_str().map(str::to_owned))
                        .collect();
                    Ok((
                        paths,
                        raw["warning"].as_str().unwrap_or_default().to_owned(),
                    ))
                },
            );
            self.archive_close(w, cx);
            center.update(cx, |s, cx| s.enqueue(ticket, cx));
            return;
        }
        let id = self.archives.start(kind);
        args["job"] = json!(id);
        self.archives.draft.as_mut().unwrap().message.clear();
        self.archives.draft.as_mut().unwrap().listing.unlock_only = false;
        self.focus.focus(w, cx);
        cx.notify();
        let pending = cx.background_executor().spawn(async move {
            let _guard = if kind != TaskKind::Create && args["shelf"].is_object() {
                Some(crate::shelf::hold(
                    &args,
                    &[args["path"].as_str().unwrap_or_default().to_owned()],
                )?)
            } else {
                None
            };
            let mut raw = archive::handle(kind.command(), &args, &home)?;
            let mut entries = pack_entries(&raw);
            entries.sort_by_cached_key(|entry| (!entry.folder, entry.path.to_lowercase()));
            raw["entries"] = Value::Null;
            let choose_app = args["path"]
                .as_str()
                .is_some_and(|path| crate::shell_menu::association::is_default(Path::new(path)));
            Ok::<_, String>(Reply {
                raw,
                entries,
                choose_app,
            })
        });
        cx.spawn_in(w, async move |this, cx| {
            let result = pending.await;
            let _ = this.update_in(cx, |b, w, cx| {
                if b.archives.job.as_ref().is_none_or(|j| j.id != id) {
                    return;
                }
                b.archives.job = None;
                if kind == TaskKind::List
                    && result.is_ok()
                    && let Some(archive) = b.archives.draft.as_ref().filter(|d| d.listing.browsing)
                    && let Some(path) = archive.paths.first()
                {
                    b.record_visit(path, false, cx);
                    b.dirty |= b.source == "recent";
                }
                let Some(d) = b.archives.draft.as_mut() else {
                    return;
                };
                match result {
                    Err(e) => {
                        if is_password(&e) {
                            d.locked = true;
                            b.focus_input(&b.archives.secret, w, cx);
                        }
                        b.archives.draft.as_mut().unwrap().message = message(&e);
                    }
                    Ok(reply) => {
                        let raw = reply.raw;
                        let warning = raw["warning"].as_str().unwrap_or_default().to_owned();
                        match kind {
                            TaskKind::List | TaskKind::Verify => {
                                d.choose_app = reply.choose_app;
                                d.entries = Arc::new(reply.entries);
                                d.listing.relist(&d.entries);
                                d.locked = raw["encrypted"] == true;
                                d.saved = raw["savedPassword"] == true;
                                d.stamp = raw["archiveStamp"].as_str().map(str::to_owned);
                                d.message = warning;
                                if verified_extract {
                                    b.archive_request(TaskKind::Extract, w, cx);
                                } else if kind == TaskKind::List && d.locked && !d.saved {
                                    b.focus_input(&b.archives.secret, w, cx);
                                }
                            }
                            TaskKind::Forget => {
                                d.saved = false;
                                d.remember = false;
                                b.focus_input(&b.archives.secret, w, cx);
                            }
                            TaskKind::Create | TaskKind::Extract => unreachable!("workspace task"),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn archive_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session.mode != Mode::Browse {
            return false;
        }
        let key = e.keystroke.key.as_str();
        if self.archives.modal() {
            if self.archives.draft.as_ref().is_some_and(|d| d.extract) && !self.archives.active() {
                self.member_key(e, w, cx);
                return true;
            }
            if key == "escape" {
                if !e.is_held {
                    self.archive_close(w, cx);
                }
                cx.stop_propagation();
            } else if self.archives.active() {
                cx.stop_propagation();
            } else if key == "enter" {
                if !e.is_held {
                    self.archive_apply(w, cx);
                }
                cx.stop_propagation();
            }
            return true;
        }
        let m = e.keystroke.modifiers;
        if !self.focus.is_focused(w)
            || !m.control
            || !m.shift
            || m.alt
            || self.creating
            || self.ops.modal()
            || !matches!(key, "z" | "e")
        {
            return false;
        }
        if !e.is_held {
            self.archive_start(key == "e", w, cx);
        }
        cx.stop_propagation();
        true
    }
}

fn label(text: &'static str, p: Palette) -> Div {
    div()
        .text_color(p.dim)
        .text_size(px(META))
        .line_height(px(18.))
        .child(text)
}
fn check(active: bool, p: Palette) -> Div {
    glyph(if active { "\u{e73a}" } else { "\u{e739}" }).text_color(if active {
        p.active
    } else {
        p.dim
    })
}
impl Browser {
    fn archive_form(&self, d: &Draft, p: Palette, cx: &Context<Self>) -> Div {
        let mut formats = div()
            .flex()
            .items_center()
            .gap_2()
            .child(label(t("压缩格式", "Archive format"), p));
        for (seven, text) in [(false, "ZIP"), (true, "7z")] {
            formats = formats.child(
                action(text, text, p, false)
                    .when(seven == d.seven, |d| {
                        d.bg(p.soft).border_color(p.active).text_color(p.active)
                    })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if let Some(d) = s.archives.draft.as_mut() {
                            let name = formatted(&s.archives.name.read(cx).value(), seven);
                            s.archives.name.update(cx, |i, cx| i.set_value(name, w, cx));
                            d.seven = seven;
                            d.message.clear();
                            cx.notify();
                        }
                    })),
            );
        }
        if d.paths.len() > 1 {
            formats = formats.child(
                div()
                    .id("separate")
                    .flex()
                    .items_center()
                    .gap_2()
                    .ml_2()
                    .cursor_pointer()
                    .child(check(d.separate, p))
                    .child(t("分别压缩", "Separate archives"))
                    .on_click(cx.listener(|s, _, w, cx| {
                        if let Some(d) = s.archives.draft.as_mut() {
                            d.separate = !d.separate;
                            d.message.clear();
                            s.focus.focus(w, cx);
                            cx.notify();
                        }
                    })),
            );
        }
        let mut form = div().flex().flex_col().gap_2().child(formats);
        if d.separate {
            form = form.child(label(
                t(
                    "按原名分别打包。重名时自动编号。",
                    "Create one archive per item. Conflicts are numbered.",
                ),
                p,
            ));
        } else {
            form = form
                .child(label(t("压缩包文件名", "Archive file name"), p))
                .child(field(Input::new(&self.archives.name), p));
        }
        form
    }

    fn password_form(&self, d: &Draft, p: Palette, cx: &Context<Self>) -> Div {
        let mut body = div().flex().flex_col().gap_2().flex_none();
        if d.locked {
            let mut options = div().flex().items_center().gap_2().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(field(Input::new(&self.archives.secret), p)),
            );
            if d.saved {
                options = options
                    .child(label(t("已记住密码", "Saved password"), p))
                    .child(
                        action("forget", t("忘记密码", "Forget password"), p, false).on_click(
                            cx.listener(|s, _, w, cx| s.archive_request(TaskKind::Forget, w, cx)),
                        ),
                    );
            } else {
                options = options.child(
                    div()
                        .id("remember")
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .child(check(d.remember, p))
                        .child(t("在本机记住密码", "Remember on this device"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            if let Some(d) = s.archives.draft.as_mut() {
                                d.remember = !d.remember;
                                cx.notify();
                            }
                        })),
                );
            }
            body = body
                .child(label(t("压缩包密码", "Archive password"), p))
                .child(options);
        }
        body
    }
    pub(super) fn archive_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let d = self.archives.draft.as_ref()?;
        let p = Palette::new(self.session.dark);
        if d.extract {
            return Some(self.archive_browser(d, p, w, cx).into_any_element());
        }
        let n = d.paths.len();
        let title = t("新建压缩包", "New archive");
        let chip = if n == 1 {
            Path::new(&d.paths[0])
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&d.paths[0])
                .to_owned()
        } else {
            crate::i18n::fmt!("已选择 {n} 项","Selected {n}";n)
        };
        let size = w.viewport_size();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(glyph("\u{e7b8}").text_color(p.active))
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_color(p.dim)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(chip),
            )
            .child(
                icon_button("archive-close", "\u{e711}", p)
                    .tooltip(crate::native_picker::view::hint(
                        if self.archives.active() {
                            t("取消", "Cancel")
                        } else {
                            t("关闭", "Close")
                        },
                        "Esc",
                    ))
                    .on_click(cx.listener(|s, _, w, cx| s.archive_close(w, cx))),
            );
        let mut panel = div()
            .flex()
            .flex_col()
            .w(px((f32::from(size.width) - 32.).clamp(316., 510.)))
            .rounded_lg()
            .bg(p.bg)
            .text_color(p.ink)
            .text_size(px(BODY))
            .line_height(px(LINE))
            .p_4()
            .gap_3()
            .shadow_lg()
            .occlude()
            .child(header);
        let mut footer = div().flex().items_center().gap_2().justify_end();
        if let Some(job) = &self.archives.job {
            let text = if job.stopping {
                t("正在取消…", "Cancelling…")
            } else {
                job.kind.label()
            };
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .py_4()
                    .child(glyph("\u{e895}").text_color(p.active))
                    .child(text),
            );
        } else {
            let mut content = div()
                .id("archive-form")
                .flex()
                .flex_col()
                .gap_2()
                .max_h(px((f32::from(size.height) - 166.).max(134.)))
                .overflow_y_scroll();
            content = content.child(self.archive_form(d, p, cx));
            content = content
                .child(label(t("保存目录", "Save to"), p))
                .child(field(Input::new(&self.archives.folder), p));
            panel = panel.child(content);
        }
        if !d.message.is_empty() {
            panel = panel.child(
                div()
                    .text_size(px(META))
                    .line_height(px(18.))
                    .line_clamp(3)
                    .text_color(p.danger)
                    .child(d.message.clone()),
            );
        }
        footer = footer.child(
            action("archive-cancel", t("取消", "Cancel"), p, false)
                .tooltip(crate::native_picker::view::hint(t("取消", "Cancel"), "Esc"))
                .on_click(cx.listener(|s, _, w, cx| s.archive_close(w, cx))),
        );
        if self.archives.job.is_none() {
            let submit = t("压缩", "Create");
            footer = footer.child(
                action("archive-apply", submit, p, true)
                    .tooltip(crate::native_picker::view::hint(submit, "Enter"))
                    .on_click(cx.listener(|s, _, w, cx| s.archive_apply(w, cx))),
            );
        }
        panel = panel.child(footer);
        Some(
            div()
                .absolute()
                .inset_0()
                .bg(rgba(0x00000075))
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Path, default_name, formatted, is_password, json, message, output, pack_entries};
    #[test]
    fn extension_changes_do_not_grow_or_erase_compound_names() {
        assert_eq!(formatted("source.tar.ZIP", true), "source.tar.7z");
        assert_eq!(formatted("source.tar.7Z", false), "source.tar.zip");
        assert_eq!(formatted("images.2026", false), "images.2026.zip");
        assert_eq!(
            default_name(&["D:\\my.dir".into()], true, Path::new(r"D:\")),
            "my.dir.zip"
        );
        assert_eq!(
            default_name(&["a".into(), "b".into()], false, Path::new(r"D:\Downloads")),
            "Downloads.zip"
        );
    }
    #[test]
    fn archive_panel_rejects_name_escape_and_relative_destination() {
        assert!(output(Path::new("relative"), "ok", false).is_err());
        for bad in [
            "",
            "..\\escape",
            "name:stream",
            "NUL",
            "/root",
            "C:\\escape",
            ".zip",
        ] {
            assert!(output(Path::new(r"C:\ok"), bad, false).is_err(), "{bad}");
        }
    }
    #[test]
    fn lists_bind_selections_to_original_ids_and_read_flags() {
        let items = pack_entries(
            &json!({"entries":[{"id":9,"path":"one/two","size":42,"encrypted":true},{"id":11,"path":"three","isDir":true}]}),
        );
        assert_eq!(
            (items[0].id, items[0].bytes, items[0].encrypted),
            (9, 42, true)
        );
        assert!(items[1].folder);
        assert!(is_password("ARCHIVE_PASSWORD_REQUIRED: Enter a password."));
        assert_eq!(message("ARCHIVE_CANCELLED: Cancelled"), "Cancelled");
    }
}
