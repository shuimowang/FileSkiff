//! Commands for the native browser only. All mutations go through the same
//! clipboard, history, collision handling and recycling code as the full UI.
use super::{
    view::{Palette, action, glyph, icon_button},
    *,
};

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Open,
    NewTab,
    SearchHere,
    Locate,
    Preview,
    NewFolder,
    Cut,
    Copy,
    Paste,
    CopyPath,
    Favorite,
    Unfavorite,
    Monitor,
    SendFiles,
    Rename,
    Dissolve,
    Pack,
    Extract,
    Recycle,
    Terminal,
    Properties,
    Reload,
    Shelf,
    Unshelve,
    ForgetVisit,
}
use Op::*;

impl Op {
    fn scope(self) -> keys::Scope {
        if self == Unshelve {
            keys::Scope::Shelf
        } else {
            keys::Scope::Main
        }
    }
    fn details(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Open => (t("打开", "Open"), "\u{e8e5}", "Enter"),
            NewTab => (t("在新标签页中打开", "Open in new tab"), "\u{e8a7}", ""),
            SearchHere => (t("在此处搜索", "Search here"), "\u{e721}", ""),
            Locate => (
                t("打开所在位置", "Open file location"),
                "\u{e8da}",
                "Ctrl+Enter",
            ),
            Preview => (t("预览", "Preview"), "\u{e890}", t("空格", "Space")),
            NewFolder => (t("新建文件夹", "New folder"), "\u{e8f4}", "Ctrl+Shift+N"),
            Cut => (t("剪切", "Cut"), "\u{e8c6}", "Ctrl+X"),
            Copy => (t("复制", "Copy"), "\u{e8c8}", "Ctrl+C"),
            Paste => (t("粘贴", "Paste"), "\u{e77f}", "Ctrl+V"),
            CopyPath => (t("复制路径", "Copy path"), "\u{e71b}", "Ctrl+Shift+C"),
            Favorite => (t("添加到常用位置", "Add to favorites"), "\u{e734}", ""),
            Unfavorite => (t("从常用位置移除", "Remove from favorites"), "\u{e735}", ""),
            Monitor => (t("文件夹监控", "Folder monitor"), "\u{e9d9}", ""),
            SendFiles => (t("局域网互传", "LAN transfer"), "\u{e968}", ""),
            Rename => (t("重命名", "Rename"), "\u{e8ac}", "F2"),
            Dissolve => (t("解散文件夹", "Dissolve folder"), "\u{e74a}", ""),
            Pack => (t("压缩", "Archive"), "\u{e7b8}", "Ctrl+Shift+Z"),
            Extract => (t("解压", "Extract"), "\u{e896}", "Ctrl+Shift+E"),
            Recycle => (t("移入回收站", "Move to Recycle Bin"), "\u{e74d}", "Del"),
            Terminal => (t("在终端中打开", "Open in terminal"), "\u{e756}", ""),
            Properties => (t("属性", "Properties"), "\u{e946}", "Alt+Enter"),
            Reload => (t("刷新", "Refresh"), "\u{e72c}", "F5"),
            Shelf => (t("加入暂存", "Add to shelf"), "\u{e7b8}", "Alt+S"),
            Unshelve => (t("从暂存移除", "Remove from shelf"), "\u{e738}", "Del"),
            ForgetVisit => (
                t("从最近访问中移除", "Remove from recent items"),
                "\u{e738}",
                "Del",
            ),
        }
    }
}
struct Menu {
    position: Point<Pixels>,
    cursor: Option<usize>,
    actions: Vec<Op>,
    generation: u64,
    paths: Vec<String>,
}

// Keep the identity captured when the editor was opened across failed
// attempts. An unrelated file could be placed at the old path while typing.
#[derive(Clone)]
struct RenameDraft {
    path: String,
    dir: bool,
    initial: Arc<OnceLock<Result<files::RenameStamp, String>>>,
}
impl RenameDraft {
    fn capture(&self) -> &Result<files::RenameStamp, String> {
        self.initial
            .get_or_init(|| files::RenameStamp::capture(&self.path))
    }
    fn apply(&self, name: &str) -> Result<String, String> {
        let before = self.capture().as_ref().map_err(Clone::clone)?;
        files::rename_checked(&self.path, name, Some(before))
    }
}

pub(super) struct State {
    pub(super) center: Option<Entity<tasks::Center>>,
    menu: Option<Menu>,
    rename: Option<RenameDraft>,
    failures: Option<RecycleReview>,
    recycle: Option<RecycleTask>,
    input: Entity<InputState>,
    rename_controls: [FocusHandle; 3],
    rename_scope: FocusHandle,
    pending: Option<&'static str>,
    // Keep operation feedback independent of navigation errors.
    notice: Option<(String, bool)>,
    serial: u64,
}

impl State {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Browser>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, |s, _, event: &InputEvent, w, cx| {
            if s.ops.rename.is_some() {
                match event {
                    InputEvent::PressEnter { .. } => s.apply_rename(w, cx),
                    InputEvent::Change => {
                        s.ops.notice = None;
                        cx.notify();
                    }
                    _ => (),
                }
            }
        })
        .detach();
        Self {
            center: None,
            menu: None,
            rename: None,
            failures: None,
            recycle: None,
            input,
            rename_controls: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            rename_scope: cx.focus_handle(),
            pending: None,
            notice: None,
            serial: 0,
        }
    }
    pub(super) fn active(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn modal(&self) -> bool {
        self.menu.is_some() || self.rename.is_some() || self.failures.is_some()
    }
    pub(super) fn dismiss_menu(&mut self) {
        self.menu = None;
    }
}

pub(super) fn name_parts(name: &str, dir: bool) -> usize {
    if dir {
        return name.len();
    }
    Path::new(name)
        .file_stem()
        .and_then(|v| v.to_str())
        .map_or(name.len(), str::len)
}

pub(super) fn rename_range(
    name: &str,
    dir: bool,
    current: std::ops::Range<usize>,
) -> std::ops::Range<usize> {
    let stem = name_parts(name, dir);
    if stem + 1 >= name.len() {
        return 0..name.len();
    }
    let suffix = stem + 1..name.len();
    if current == (0..stem) {
        suffix
    } else if current == suffix {
        0..name.len()
    } else {
        0..stem
    }
}

include!("recycle_review.rs");

fn recycle_result(v: &Value) -> Result<(), String> {
    if let Some(first) = v["failures"].as_array().and_then(|f| f.first()) {
        let count = v["failures"].as_array().unwrap().len();
        let file = first["path"]
            .as_str()
            .and_then(|s| Path::new(s).file_name())
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let reason = first["reason"].as_str().unwrap_or_default();
        return Err(format!(
            "{} · {count} · {file} · {reason}",
            t("未能移入回收站", "Could not recycle")
        ));
    }
    Ok(())
}

// The Shell can report a copied directory and every descendant. Only reveal
// the top-level results it actually returned, including numbered duplicates.
fn output_paths(mut paths: Vec<String>, destination: &str) -> Vec<String> {
    let folder = files::path_key(Path::new(destination));
    let mut seen = std::collections::HashSet::new();
    paths.retain(|p| {
        let path = Path::new(p);
        path.is_absolute()
            && path
                .parent()
                .is_some_and(|parent| files::path_key(parent) == folder)
            && seen.insert(files::path_key(path))
    });
    paths
}

fn ordered_path_text(shown: &[usize], selected: &BTreeSet<usize>, rows: &[Row]) -> String {
    let mut text = String::new();
    for &id in shown {
        if selected.contains(&id) {
            if !text.is_empty() {
                text.push_str("\r\n");
            }
            text.push_str(&rows[id].path);
        }
    }
    text
}

impl Browser {
    pub(super) fn operation_paths(&self) -> Vec<String> {
        self.selected
            .iter()
            .filter_map(|id| self.rows.get(*id).map(|r| r.path.clone()))
            .collect()
    }
    pub(super) fn shelf_request(&self) -> Value {
        let mut ids = Vec::new();
        let mut revision = None;
        for i in &self.selected {
            if let Some((id, rev)) = self.rows.get(*i).and_then(|r| r.shelf) {
                ids.push(id);
                revision = Some(rev);
            }
        }
        json!({"ids":ids,"revision":revision})
    }
    fn other_modal(&self) -> bool {
        self.bulk.modal() || self.archives.modal() || self.bin.modal()
    }
    fn can_perform(&self, op: Op) -> bool {
        if self.session.mode != Mode::Browse
            || self.other_modal()
            || self.journal.active()
            || self.creating
            || self.ops.active()
            || self.ops.rename.is_some()
        {
            return false;
        }
        let folder = self.source.is_empty();
        let shelf = self.source == "shelf";
        let n = self.selected.len();
        let single = n == 1 && self.at().is_some();
        match op {
            Reload => true,
            NewFolder | Paste => folder && !self.busy,
            Open | Preview | Locate => single,
            Cut | Shelf => n > 0 && !shelf,
            Recycle => n > 0 && !shelf && self.source != "recent",
            ForgetVisit => self.source == "recent" && self.recent.ready() && !self.busy && n > 0,
            Unshelve => n > 0 && shelf,
            Copy => n > 0,
            Rename => {
                n > 0
                    && !shelf
                    && (n > 1
                        || self
                            .at()
                            .is_some_and(|r| Path::new(&r.path).parent().is_some()))
            }
            Dissolve => {
                single
                    && !shelf
                    && self
                        .at()
                        .is_some_and(|r| r.dir && Path::new(&r.path).parent().is_some())
            }
            Pack => n > 0,
            Extract => n > 0 && self.can_extract(),
            SearchHere => {
                !shelf && ((n == 0 && folder) || (single && self.at().is_some_and(|r| r.dir)))
            }
            NewTab => {
                if single {
                    self.at().is_some_and(|r| r.dir)
                } else {
                    n == 0 && folder
                }
            }
            CopyPath | Terminal => n > 0 || folder,
            Favorite | Unfavorite | Monitor => {
                folder && (n == 0 || (single && self.at().is_some_and(|r| r.dir)))
            }
            SendFiles => {
                (1..=128).contains(&n)
                    && self
                        .selected
                        .iter()
                        .all(|id| self.rows.get(*id).is_some_and(|r| !r.dir))
            }
            Properties => single || (n == 0 && folder),
        }
    }
    pub(super) fn notify_operation(
        &mut self,
        text: String,
        is_error: bool,
        cx: &mut Context<Self>,
    ) {
        self.ops.serial = self.ops.serial.wrapping_add(1);
        let serial = self.ops.serial;
        self.ops.notice = Some((text, is_error));
        cx.notify();
        if !is_error {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(2200))
                    .await;
                let _ = this.update(cx, |s, cx| {
                    if s.ops.serial == serial {
                        s.ops.notice = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
    // Never read the then-current selection in a worker. Commands bind to
    // the snapshot the user saw when invoking the operation.
    pub(super) fn perform_job(
        &mut self,
        label: &'static str,
        success: &'static str,
        refresh: bool,
        operation: impl FnOnce() -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.output_job(
            label,
            success,
            refresh,
            move || operation().map(|_| Vec::new()),
            cx,
        );
    }
    fn output_job(
        &mut self,
        label: &'static str,
        success: &'static str,
        refresh: bool,
        operation: impl FnOnce() -> Result<Vec<String>, String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.ops.active() {
            return;
        }
        self.ops.pending = Some(label);
        self.ops.notice = None;
        cx.notify();
        let task = cx.background_executor().spawn(async move { operation() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.ops.pending = None;
                match result {
                    Ok(paths) => {
                        if !success.is_empty() {
                            s.notify_operation(success.into(), false, cx);
                        }
                        if !paths.is_empty() {
                            cx.emit(PaneEvent::Reveal(paths));
                        } else if refresh {
                            cx.emit(PaneEvent::Refresh);
                        }
                    }
                    Err(err) => {
                        s.notify_operation(err, true, cx);
                        if refresh {
                            cx.emit(PaneEvent::Refresh);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn transfer_to(
        &mut self,
        dest: String,
        moving: bool,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_perform(Copy) || self.ops.modal() {
            return;
        }
        let paths = self.operation_paths();
        let shelf = (self.source == "shelf").then(|| self.shelf_request());
        self.queue_transfer(paths, dest, moving, shelf, cx);
    }

    fn queue_transfer(
        &mut self,
        paths: Vec<String>,
        dest: String,
        moving: bool,
        shelf: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(center) = self.ops.center.clone() else {
            return;
        };
        let ticket =
            tasks::Ticket::transfer(paths.into(), dest, moving, move |selected, output_dir| {
                let outputs = if let Some(mut args) = shelf {
                    args["action"] = json!(if moving { "move" } else { "copy" });
                    args["path"] = json!(output_dir);
                    let response = crate::shelf::request(&args)?;
                    if let Some(v) = response["warning"].as_str().filter(|v| !v.is_empty()) {
                        return Err(v.to_owned());
                    }
                    crate::strings(&response, "outputs")?
                } else {
                    files::transfer(selected, output_dir, moving)?
                };
                Ok(output_paths(outputs, output_dir))
            });
        center.update(cx, |c, cx| c.enqueue(ticket, cx));
    }
    fn queue_paste(&mut self, cx: &mut Context<Self>) {
        let Some(center) = self.ops.center.clone() else {
            return;
        };
        let dest = self.session.path.clone();
        self.ops.pending = Some(t("粘贴", "Paste"));
        cx.notify();
        let work = cx.background_spawn(async move {
            let paste = files::paste_snapshot()?;
            Ok::<_, String>(tasks::Ticket::transfer(
                paste.paths.clone(),
                dest,
                paste.cut,
                move |_, target| paste.apply(target).map(|p| output_paths(p, target)),
            ))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                s.ops.pending = None;
                match result {
                    Ok(job) => center.update(cx, |c, cx| c.enqueue(job, cx)),
                    Err(e) => s.notify_operation(e, true, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.ops.active() {
            return;
        }
        self.ops.rename = None;
        self.ops.notice = None;
        self.focus.focus(w, cx);
        cx.notify();
    }
    fn apply_rename(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.ops.active() {
            return;
        }
        let Some(draft) = self.ops.rename.clone() else {
            return;
        };
        let name = self.ops.input.read(cx).value().to_string();
        if Path::new(&draft.path).file_name().and_then(|v| v.to_str()) == Some(name.as_str()) {
            return self.cancel_rename(w, cx);
        }
        if let Err(err) = files::child_path(Path::new(""), &name) {
            self.notify_operation(err, true, cx);
            return;
        }
        self.ops.pending = Some(t("重命名", "Rename"));
        self.ops.notice = None;
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { draft.apply(&name) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.ops.pending = None;
                match result {
                    Ok(path) => {
                        if let Some(original) = s.ops.rename.take() {
                            s.committed_search_renames([(original.path.as_str(), path.as_str())]);
                        }
                        s.focus.focus(w, cx);
                        s.notify_operation(t("完成", "Done").to_owned(), false, cx);
                        cx.emit(PaneEvent::Reveal(vec![path]));
                    }
                    Err(err) => {
                        // Preserve the attempted name, including its extension,
                        // and leave the caret ready to resolve a name collision.
                        s.notify_operation(err, true, cx);
                        s.ops.input.update(cx, |input, cx| input.focus(w, cx));
                        cx.emit(PaneEvent::Refresh);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn item_properties(&mut self, pos: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.session.mode != Mode::Browse
            || self.source == "bin"
            || self.creating
            || self.other_modal()
            || self.ops.modal()
            || self.ops.active()
            || self.shown.get(pos).is_none()
        {
            return;
        }
        self.select(pos, false, false, w, cx);
        self.dispatch_op(Properties, w, cx);
    }
    pub(super) fn can_send_selection(&self) -> bool {
        self.can_perform(SendFiles)
    }

    // External menu verbs are an allowlist. In particular, never turn a
    // failed archive request into Open, or a duplicate pin into Unfavorite.
    pub(super) fn shell_operation(
        &mut self,
        action: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let op = match action {
            "search" if self.selected.is_empty() => SearchHere,
            "favorite" if self.selected.is_empty() => Favorite,
            "shelf" => Shelf,
            "rename" => Rename,
            "zip" | "7z" => Pack,
            "browse" | "extract-here" | "extract-to" | "smart-extract" => Extract,
            _ => return false,
        };
        if !self.can_perform(op) || !self.source.is_empty() || self.busy || self.ops.modal() {
            return false;
        }
        match op {
            Pack | Extract => self.shell_archive(action, w, cx),
            Favorite => self.pin_current_folder(cx),
            _ => {
                self.dispatch_op(op, w, cx);
                true
            }
        }
    }

    fn dispatch_op(&mut self, op: Op, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(m) = self.ops.menu.take() {
            cx.notify();
            if self.generation != m.generation || self.operation_paths() != m.paths {
                return;
            }
        }
        if !self.can_perform(op) {
            return;
        }
        if matches!(op, Shelf | Cut | Rename | Recycle | Pack | Locate)
            && self.review_search_change(cx)
        {
            return;
        }
        self.ops.notice = None;
        let paths = self.operation_paths();
        let path = paths
            .first()
            .cloned()
            .unwrap_or_else(|| self.session.path.clone());
        let label = op.details().0;
        match op {
            Open => self.accept(w, cx),
            Preview => self.preview(cx),
            NewTab => cx.emit(PaneEvent::OpenTab(path)),
            SearchHere => self.search_in(path, w, cx),
            Locate if self.is_shelf_panel() => {
                if let Some(folder) = Path::new(&path).parent() {
                    cx.emit(PaneEvent::ShelfFolder(
                        folder.to_string_lossy().into_owned(),
                        Some(path),
                    ))
                }
            }
            Locate if self.source == "search" => self.locate_result(w, cx),
            Locate => {
                if let Some(parent) = Path::new(&path).parent() {
                    self.go_and_select(parent.to_string_lossy().into_owned(), Some(path), w, cx);
                }
            }
            Reload => self.manual_refresh(w, cx),
            Favorite | Unfavorite => {
                // Another pane can change the pin while this menu is open.
                if self.is_favorite_path(&path, cx) == Some(op == Unfavorite) {
                    self.toggle_favorite_path(path, cx);
                }
            }
            Monitor | SendFiles => cx.emit(PaneEvent::Services(op == Monitor)),
            NewFolder => self.ask_folder(w, cx),
            Terminal => {
                let dir = if paths.len() == 1 && self.at().is_some_and(|r| r.dir) {
                    path
                } else if !self.source.is_empty()
                    && let Some(parent) = Path::new(&path).parent()
                {
                    parent.to_string_lossy().into_owned()
                } else {
                    self.session.path.clone()
                };
                self.perform_job(
                    label,
                    "",
                    false,
                    move || files::open_terminal(&dir, "auto"),
                    cx,
                );
            }
            Properties => {
                self.perform_job(label, "", false, move || files::show_properties(&path), cx)
            }
            Dissolve => self.start_bulk(true, w, cx),
            Pack | Extract => self.archive_start(op == Extract, w, cx),
            Rename if paths.len() > 1 => self.start_bulk(false, w, cx),
            Rename => {
                let Some(row) = self.at() else {
                    return;
                };
                // Recent items and search results can have display names that
                // aren't the filename on disk. Always edit the actual basename.
                let Some(name) = Path::new(&path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
                else {
                    return;
                };
                let end = name_parts(&name, row.dir);
                let draft = RenameDraft {
                    path,
                    dir: row.dir,
                    initial: Arc::new(OnceLock::new()),
                };
                self.ops.rename = Some(draft.clone());
                cx.background_executor()
                    .spawn(async move {
                        let _ = draft.capture();
                    })
                    .detach();
                self.ops.input.update(cx, |input, cx| {
                    input.set_value(name, w, cx);
                    input.focus(w, cx);
                    input.set_selected_range(0..end, cx);
                });
                cx.notify();
            }
            Cut | Copy => {
                let shelf = (self.source == "shelf").then(|| self.shelf_request());
                let ok = if op == Cut {
                    t("已剪切", "Cut to clipboard")
                } else {
                    t("已复制", "Copied")
                };
                self.perform_job(
                    label,
                    ok,
                    false,
                    move || {
                        if let Some(mut ticket) = shelf {
                            ticket["action"] = json!("clipboard");
                            crate::shelf::request(&ticket).map(drop)
                        } else {
                            files::copy_file_paths(&paths, op == Cut)
                        }
                    },
                    cx,
                );
            }
            CopyPath => {
                let value = if paths.len() < 2 {
                    path
                } else {
                    ordered_path_text(&self.shown, &self.selected, &self.rows)
                };
                self.perform_job(
                    label,
                    t("已复制路径", "Path copied"),
                    false,
                    move || files::copy_text(&value),
                    cx,
                );
            }
            Paste => self.queue_paste(cx),
            Recycle => self.recycle_native(paths, None, cx),
            ForgetVisit => self.forget_recent(false, w, cx),
            Shelf => self.add_to_shelf(paths, cx),
            Unshelve => {
                let mut ticket = self.shelf_request();
                ticket["action"] = json!("remove");
                self.mutate_shelf(ticket, false, cx);
            }
        }
    }

    pub(super) fn mutate_shelf(&mut self, args: Value, add: bool, cx: &mut Context<Self>) {
        if self.ops.active() || self.session.mode != Mode::Browse {
            return;
        }
        self.ops.pending = Some(t("暂存", "Shelf"));
        cx.notify();
        let task = cx.background_spawn(async move { crate::shelf::request(&args) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.ops.pending = None;
                match result {
                    Ok(data) => {
                        let n = data["added"].as_u64().unwrap_or_default();
                        let note = if add && n == 0 {
                            t("已在暂存中", "Already on the shelf").to_owned()
                        } else if add {
                            crate::i18n::fmt!("已暂存 {n} 项","Added {n} to shelf";n)
                        } else {
                            t(
                                "已从暂存移除，源文件未变。",
                                "Removed from the shelf. Source files kept.",
                            )
                            .to_owned()
                        };
                        s.notify_operation(note, false, cx);
                        cx.emit(PaneEvent::ShelfUpdated(add));
                    }
                    Err(e) => {
                        s.notify_operation(e, true, cx);
                        cx.emit(PaneEvent::ShelfUpdated(false));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn import_paths(
        &mut self,
        paths: Vec<String>,
        dest: String,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.mode != Mode::Browse
            || self.other_modal()
            || self.ops.active()
            || self.ops.modal()
            || self.creating
            || paths.is_empty()
        {
            return;
        }
        self.queue_transfer(paths, dest, false, None, cx);
    }

    pub(super) fn ops_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.session.mode != Mode::Browse || self.creating || self.other_modal() {
            return false;
        }
        let key = e.keystroke.key.as_str();
        if key == "escape"
            && self.ops.menu.is_none()
            && let Some(job) = &mut self.ops.recycle
            && !job.hidden
            && job.meter.elapsed() >= progress::SHOW_AFTER
        {
            job.hidden = true;
            self.focus.focus(w, cx);
            cx.notify();
            cx.stop_propagation();
            return true;
        }
        if self.ops.failures.is_some() {
            if key == "escape" && !self.ops.active() {
                self.ops.failures = None;
                cx.notify();
            }
            cx.stop_propagation();
            return true;
        }
        if self.ops.rename.is_some() {
            let focused = self
                .ops
                .rename_controls
                .iter()
                .position(|h| h.is_focused(w));
            if self.ops.active() {
                cx.stop_propagation();
                w.prevent_default();
            } else if key == "tab" {
                let next =
                    (focused.unwrap_or(3) + if e.keystroke.modifiers.shift { 3 } else { 1 }) % 4;
                if next == 3 {
                    self.ops.input.update(cx, |field, cx| field.focus(w, cx));
                } else {
                    self.ops.rename_controls[next].focus(w, cx);
                }
                w.prevent_default();
                cx.stop_propagation();
                cx.notify();
            } else if let Some(target) = focused
                && matches!(key, "enter" | "space")
            {
                if !e.is_held {
                    match target {
                        0 => self.apply_rename(w, cx),
                        1 => self.cancel_rename(w, cx),
                        _ => self.ops.input.update(cx, |field, cx| field.focus(w, cx)),
                    }
                }
                w.prevent_default();
                cx.stop_propagation();
            } else if key == "escape" {
                self.cancel_rename(w, cx);
                cx.stop_propagation();
            } else if key == "f2" && e.keystroke.modifiers == Modifiers::default() {
                if !e.is_held {
                    let dir = self.ops.rename.as_ref().is_some_and(|r| r.dir);
                    self.ops.input.update(cx, |input, cx| {
                        input.focus(w, cx);
                        let name = input.value().to_string();
                        let range = rename_range(&name, dir, input.selected_range());
                        input.set_selected_range(range, cx);
                    });
                }
                cx.stop_propagation();
            } else if key == "enter" && e.is_held {
                cx.stop_propagation();
            }
            // Let InputState consume editing shortcuts.
            return true;
        }
        if let Some(menu) = self.ops.menu.as_mut() {
            let count = menu.actions.len();
            match key {
                "up" | "down" | "home" | "end" => {
                    menu.cursor = Some(match key {
                        "up" => menu.cursor.map_or(count - 1, |i| (i + count - 1) % count),
                        "down" => menu.cursor.map_or(0, |i| (i + 1) % count),
                        "home" => 0,
                        _ => count - 1,
                    });
                    cx.notify();
                }
                "enter" if !e.is_held => {
                    if let Some(i) = menu.cursor {
                        let op = menu.actions[i];
                        self.dispatch_op(op, w, cx);
                    }
                }
                "escape" => {
                    self.ops.dismiss_menu();
                    cx.notify();
                }
                _ => (),
            }
            cx.stop_propagation();
            return true;
        }
        if !self.focus.is_focused(w) {
            return false;
        }
        let m = e.keystroke.modifiers;
        let op = match (m.control, m.shift, m.alt, key) {
            (true, false, false, "c") => Copy,
            (true, false, false, "x") => Cut,
            (true, false, false, "v") => Paste,
            (true, true, false, "c") => CopyPath,
            (false, false, true, "s") if !self.selected.is_empty() => Shelf,
            (true, false, false, "enter") if matches!(self.source.as_str(), "recent" | "shelf") => {
                Locate
            }
            (false, false, false, "f2") => Rename,
            (false, false, false, "delete") => self.remove_op(),
            (false, false, true, "enter") => Properties,
            (false, true, false, "f10") | (false, false, false, "menu" | "contextmenu") => {
                if !e.is_held {
                    let row = menu_selection(self.cursor, &self.shown, &self.selected);
                    let pos = self.keyboard_menu_position(row);
                    self.open_context(row, pos, w, cx);
                }
                cx.stop_propagation();
                return true;
            }
            (false, false, false, "escape") if self.ops.notice.is_some() => {
                self.ops.notice = None;
                cx.notify();
                cx.stop_propagation();
                return true;
            }
            _ => return false,
        };
        // Holding Delete should never remove the next item after an automatic refresh.
        if !e.is_held {
            self.dispatch_op(op, w, cx);
        }
        cx.stop_propagation();
        true
    }

    fn keyboard_menu_position(&self, row: Option<usize>) -> Point<Pixels> {
        // Use this pane's viewport, even when the pointer is on another screen.
        let scroll = self.scroll.0.borrow();
        let bounds = scroll.base_handle.bounds();
        let offset = scroll.base_handle.offset();
        let Some(index) = row else {
            return bounds.origin + point(px(24.), px(24.));
        };
        let cols = self.columns();
        let height = self.measured_rows().height;
        let x =
            24. + (index % cols) as f32 * (f32::from(bounds.size.width) - 8.).max(0.) / cols as f32;
        let y = f32::from(offset.y) + (index / cols + 1) as f32 * height;
        bounds.origin
            + point(
                px(x),
                px(y.clamp(0., f32::from(bounds.size.height).max(0.))),
            )
    }
    pub(super) fn open_context(
        &mut self,
        row: Option<usize>,
        pos: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.mode != Mode::Browse
            || self.other_modal()
            || self.journal.active()
            || self.creating
            || self.ops.active()
            || self.ops.rename.is_some()
        {
            return;
        }
        self.ops.notice = None;
        self.focus.focus(w, cx);
        self.user_selection(cx);
        if let Some(pos) = row {
            let Some(id) = self.shown.get(pos).copied() else {
                return;
            };
            if !self.selected.contains(&id) {
                self.select(pos, false, false, w, cx);
            } else {
                self.focus_only = None;
                self.cursor = Some(pos);
            }
        } else {
            self.clear_selection(w, cx);
        }
        let choices: &[Op] = if row.is_none() {
            &[
                NewFolder, Paste, Reload, NewTab, SearchHere, CopyPath, Favorite, Unfavorite,
                Monitor, Terminal, Properties,
            ]
        } else {
            &[
                Open,
                NewTab,
                SearchHere,
                Locate,
                Preview,
                Favorite,
                Unfavorite,
                Monitor,
                Cut,
                Copy,
                CopyPath,
                Shelf,
                SendFiles,
                Rename,
                Dissolve,
                Pack,
                Extract,
                Recycle,
                Unshelve,
                ForgetVisit,
                Terminal,
                Properties,
            ]
        };
        let pinned = if self.can_perform(Favorite) {
            let path = self
                .at()
                .map_or(self.session.path.as_str(), |r| r.path.as_str());
            self.is_favorite_path(path, cx)
        } else {
            None
        };
        let actions = choices
            .iter()
            .copied()
            .filter(|op| self.can_perform(*op) && (*op != Locate || !self.source.is_empty()))
            .filter(|op| match op {
                Favorite => pinned == Some(false),
                Unfavorite => pinned == Some(true),
                _ => true,
            })
            .collect::<Vec<_>>();
        if !actions.is_empty() {
            self.ops.menu = Some(Menu {
                position: pos,
                cursor: None,
                actions,
                generation: self.generation,
                paths: self.operation_paths(),
            });
        }
        cx.notify();
    }
    fn remove_op(&self) -> Op {
        match self.source.as_str() {
            "shelf" => Unshelve,
            "recent" => ForgetVisit,
            _ => Recycle,
        }
    }
    pub(super) fn ops_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = Palette::new(self.session.dark);
        let mut tools = div().flex().items_center().gap_1().flex_shrink_0();
        for (id, op) in [
            ("create-folder", NewFolder),
            ("cut", Cut),
            ("copy", Copy),
            ("paste", Paste),
            ("rename", Rename),
            ("recycle", self.remove_op()),
            ("terminal", Terminal),
        ] {
            let (title, icon, key) = op.details();
            let title = if op == Rename && self.selected.len() > 1 {
                t("批量重命名", "Batch rename")
            } else {
                title
            };
            let enabled = self.can_perform(op);
            if op == Cut || op == Terminal {
                tools = tools.child(div().bg(p.edge).h(px(17.)).w(px(1.)));
            }
            let button = super::view::command_icon(id, icon, p, enabled, op == Recycle)
                .role(Role::Button)
                .aria_label(title)
                .w(px(28.))
                .h(px(28.))
                .tooltip(super::view::hint_in(op.scope(), title, key))
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |s, _, w, cx| s.dispatch_op(op, w, cx)))
                });
            tools = tools.child(button);
        }
        tools.into_any_element()
    }
    pub(super) fn ops_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let p = Palette::new(self.session.dark);
        if self.ops.menu.is_none() && self.ops.recycle.is_some() {
            return self.recycle_progress(w, p, cx);
        }
        if self.ops.failures.is_some() {
            return Some(self.review_overlay(p, cx));
        }
        if let Some(menu) = &self.ops.menu {
            // Keep the last actions reachable on short displays. Reserve
            // space for the window margin, padding and three separators.
            let row_height = ((f32::from(w.viewport_size().height) - 60.)
                / menu.actions.len() as f32)
                .floor()
                .clamp(20., 29.);
            let mut panel = div()
                .flex()
                .flex_col()
                .w(px(260.))
                .p_1()
                .bg(p.group)
                .text_color(p.ink)
                .text_size(px(13.))
                .border_1()
                .border_color(p.edge)
                .rounded_lg()
                .shadow_lg()
                .occlude()
                .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                    s.ops.dismiss_menu();
                    cx.notify();
                }))
                .on_scroll(|_, _, cx| cx.stop_propagation());
            for (i, op) in menu.actions.iter().copied().enumerate() {
                let (title, mark, key) = op.details();
                let key = keys::caption(cx, op.scope(), key);
                let title = if op == Rename && self.selected.len() > 1 {
                    t("批量重命名", "Batch rename")
                } else {
                    title
                };
                if i > 0 && matches!(op, Cut | Rename | Terminal) {
                    panel = panel.child(div().mx_2().my_1().h(px(1.)).bg(p.divider));
                }
                let row = div()
                    .id(("ops-row", i))
                    .flex()
                    .h(px(row_height))
                    .items_center()
                    .px_2()
                    .gap_2()
                    .cursor_pointer()
                    .rounded_md()
                    .when(menu.cursor == Some(i), |d| d.bg(p.soft))
                    .hover(move |d| d.bg(p.over))
                    .child(glyph(mark).w(px(21.)).text_color(if op == Recycle {
                        p.danger
                    } else {
                        p.dim
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(title)
                            .when(op == Recycle, |d| d.text_color(p.danger)),
                    )
                    .child(div().text_size(px(11.)).text_color(p.dim).child(key))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        cx.stop_propagation();
                        s.dispatch_op(op, w, cx);
                    }));
                panel = panel.child(row);
            }
            let menu = anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(panel);
            return Some(deferred(menu).with_priority(3).into_any_element());
        }
        if let Some(draft) = &self.ops.rename {
            let field = super::view::field(Input::new(&self.ops.input), p);
            use gpui_component::FocusTrapElement;
            let [apply, cancel, path] = &self.ops.rename_controls;
            let expanded = path.is_focused(w);
            // The editor already shows the file name. On a long path, reserve
            // the end of this line for the parent that distinguishes siblings.
            let location =
                if !expanded && unicode_width::UnicodeWidthStr::width(draft.path.as_str()) > 48 {
                    Path::new(&draft.path)
                        .parent()
                        .and_then(Path::to_str)
                        .unwrap_or(&draft.path)
                } else {
                    &draft.path
                };
            let panel = div()
                .flex()
                .flex_col()
                .w(px(416.))
                .max_w(relative(0.96))
                .rounded_lg()
                .bg(p.bg)
                .text_color(p.ink)
                .p_5()
                .gap_3()
                .shadow_lg()
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(t("重命名", "Rename")),
                )
                .child(
                    div()
                        .id("rename-location")
                        .tab_index(0)
                        .track_focus(path)
                        .cursor_pointer()
                        .text_color(if expanded { p.active } else { p.dim })
                        .text_size(px(12.))
                        .when(!expanded, |d| d.truncate().text_ellipsis_middle())
                        .when(expanded, |d| d.max_h(px(110.)).overflow_y_scroll())
                        .tooltip(view::hint(draft.path.clone(), ""))
                        .on_click(cx.listener(|s, _, w, cx| {
                            s.ops.rename_controls[2].focus(w, cx);
                            cx.notify();
                        }))
                        .child(location.to_owned()),
                )
                .child(field)
                .when_some(self.ops.notice.as_ref(), |d, (msg, _)| {
                    d.child(
                        div()
                            .text_color(p.danger)
                            .text_size(px(12.))
                            .child(msg.clone()),
                    )
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            action("cancel-rename", t("取消", "Cancel"), p, false)
                                .tab_index(2)
                                .track_focus(cancel)
                                .focus_visible(move |d| d.border_color(p.active).bg(p.soft))
                                .on_click(cx.listener(|s, _, w, cx| s.cancel_rename(w, cx))),
                        )
                        .child(
                            action("apply-rename", t("重命名", "Rename"), p, true)
                                .tab_index(1)
                                .track_focus(apply)
                                .focus_visible(move |d| d.border_2().border_color(p.ink))
                                .when(self.ops.active(), |d| d.opacity(0.4))
                                .on_click(cx.listener(|s, _, w, cx| s.apply_rename(w, cx))),
                        ),
                );
            return Some(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_center()
                    .items_center()
                    .bg(rgba(0x00000065))
                    .occlude()
                    .tab_group()
                    .child(panel)
                    .focus_trap("edit-rename", &self.ops.rename_scope)
                    .into_any_element(),
            );
        }
        let pending = self.ops.active() || self.journal.active();
        let (message, error) = if let Some(label) = self.journal.progress().or(self.ops.pending) {
            (label.to_owned(), false)
        } else {
            self.ops.notice.clone()?
        };
        let note = div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .text_size(px(13.))
            .max_w(px(525.))
            .bg(p.bg)
            .rounded_lg()
            .border_1()
            .border_color(p.edge)
            .shadow_md()
            .text_color(if error { p.danger } else { p.ink })
            .child(glyph(if error {
                "\u{e7ba}"
            } else if pending {
                "\u{e823}"
            } else {
                "\u{e73e}"
            }))
            .child(div().min_w_0().child(message))
            .when(!pending, |d| {
                d.child(
                    icon_button("close-toast", "\u{e711}", p)
                        .tooltip(super::view::hint(t("关闭", "Close"), "Esc"))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.ops.notice = None;
                            cx.notify();
                        })),
                )
            });
        let anchor = point(
            w.viewport_size().width - px(20.),
            w.viewport_size().height - px(48.),
        );
        Some(
            deferred(
                anchored()
                    .position(anchor)
                    .anchor(Anchor::BottomRight)
                    .snap_to_window_with_margin(px(10.))
                    .child(note),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

// Keyboard context menus must not turn a stale cursor into a new selection.
fn menu_selection(
    cursor: Option<usize>,
    shown: &[usize],
    selected: &BTreeSet<usize>,
) -> Option<usize> {
    if selected.is_empty() {
        return None;
    }
    cursor
        .filter(|i| shown.get(*i).is_some_and(|id| selected.contains(id)))
        .or_else(|| shown.iter().position(|id| selected.contains(id)))
}

#[cfg(test)]
mod tests {
    use super::{
        RenameDraft, menu_selection, name_parts, output_paths, recycle_result, rename_range,
    };
    use serde_json::json;
    #[test]
    fn copy_text_follows_display_order_without_changing_transfer_order() {
        let rows = ["A", "B", "C"].map(|name| super::Row::folder(name.to_owned()));
        let selection = [0, 1, 2].into_iter().collect();
        assert_eq!(
            super::ordered_path_text(&[2, 1, 0], &selection, &rows),
            "C\r\nB\r\nA"
        );
        assert_eq!(
            super::ordered_path_text(&[1, 2], &selection, &rows),
            "B\r\nC"
        );
        assert_eq!(
            super::ordered_path_text(&[2, 1, 0], &[0, 2].into(), &rows),
            "C\r\nA"
        );
    }
    #[test]
    fn keyboard_menu_targets_only_selected_rows_after_sorting() {
        let selected = [3, 8].into_iter().collect();
        let shown = [7, 8, 3];
        assert_eq!(menu_selection(Some(2), &shown, &selected), Some(2));
        for cursor in [None, Some(0), Some(8)] {
            assert_eq!(menu_selection(cursor, &shown, &selected), Some(1));
        }
        assert_eq!(menu_selection(Some(0), &shown, &Default::default()), None);
    }
    #[test]
    fn repeated_f2_selects_suffix_then_full_name_then_stem() {
        let name = "示例🦀.tar.附件";
        let stem = 0..name_parts(name, false);
        let suffix = rename_range(name, false, stem.clone());
        assert_eq!(&name[suffix.clone()], "附件");
        let full = rename_range(name, false, suffix);
        assert_eq!(full, 0..name.len());
        assert_eq!(rename_range(name, false, full), stem);
        assert_eq!(rename_range(name, true, 0..0), 0..name.len());
        assert_eq!(rename_range(".env", false, 0..4), 0..4);
    }
    #[test]
    fn filename_stem_selection_uses_real_utf8_byte_offsets() {
        for (name, dir, selected) in [
            ("新建文档 📎.zip", false, "新建文档 📎"),
            ("目录.xxx", true, "目录.xxx"),
            (".env", false, ".env"),
            ("备份.tar.gz", false, "备份.tar"),
            ("No suffix", false, "No suffix"),
        ] {
            assert_eq!(&name[..name_parts(name, dir)], selected);
        }
    }
    #[test]
    fn partial_recycling_reports_failure_not_success() {
        assert!(recycle_result(&json!({"completed":1,"failures":[]})).is_ok());
        let failed = recycle_result(
            &json!({"completed":1,"failures":[{"path":"D:\\locked.txt","reason":"in use"}]}),
        )
        .unwrap_err();
        assert!(failed.contains("locked.txt") && failed.contains("in use"));
    }
    #[test]
    fn reveal_uses_only_actual_distinct_destination_roots() {
        let names = [
            r"D:\收件\文件 (2).txt",
            r"D:\收件\目录",
            r"D:\收件\目录\内部项目",
            r"E:\源\文件.txt",
            r"D:\收件\目录",
        ];
        let items = names.iter().map(|s| s.to_string()).collect();
        assert_eq!(output_paths(items, r"d:\收件\"), &names[..2]);
    }
    #[test]
    fn stale_rename_cannot_rename_a_replacement() {
        // Even a rejected rename records a history entry. Serialize with
        // the transfer and recycling tests that inspect this same journal.
        let _history = crate::files::HISTORY_TEST_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("original.txt");
        std::fs::write(&source, b"original").unwrap();
        let draft = RenameDraft {
            path: source.to_str().unwrap().to_owned(),
            dir: false,
            initial: Default::default(),
        };
        assert!(draft.capture().is_ok());
        std::fs::rename(&source, root.path().join("retained.txt")).unwrap();
        std::fs::create_dir(&source).unwrap();
        assert!(draft.apply("requested.txt").is_err());
        assert!(source.is_dir());
        assert!(!root.path().join("requested.txt").exists());
    }
}
