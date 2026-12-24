use super::*;
#[derive(Clone, Copy)]
pub(super) enum CommandId {
    Open,
    OpenInTab,
    Preview,
    Locate,
    Properties,
    CopyPath,
    Copy,
    Cut,
    Paste,
    ToShelf,
    AddFolder,
    Reload,
    Layout,
    Tasks,
    OpenHere,
}

fn choose_folder(path: &str, roots: &[String]) -> Result<Option<String>, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.args(["--pick-folder", "--json", "--no-dialog"]);
    if !path.is_empty() && Path::new(path).is_dir() {
        cmd.args(["--initial-dir", path]);
    }
    for root in roots {
        cmd.args(["--index-root", root]);
    }
    let output = cmd
        .env_remove("FILESKIFF_DIALOG_ORIGIN")
        .env_remove("FILESKIFF_DIALOG_DIRECT")
        .env_remove("FILESKIFF_DIALOG_RETURN")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    let receipt: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    if output.status.code() == Some(1) && receipt["cancelled"] == true {
        return Ok(None);
    }
    if output.status.success()
        && receipt["ok"] == true
        && let Some(path) = receipt["paths"][0].as_str()
        && data::in_scope(path, roots)
        && Path::new(path).is_dir()
    {
        return Ok(Some(path.to_owned()));
    }
    Err(receipt["message"]
        .as_str()
        .unwrap_or(t("请选择有效的文件夹。", "Choose an existing folder."))
        .to_string())
}

impl Board {
    pub(super) fn select_path(
        &mut self,
        path: &str,
        ctrl: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(g) = self.groups.get(self.active) else {
            return;
        };
        if let Some(pos) = self.shown.iter().position(|i| g.items[*i].path == path) {
            self.select_pos(pos, ctrl, shift, cx);
        }
    }
    pub(super) fn select_pos(
        &mut self,
        pos: usize,
        ctrl: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(&idx) = self.shown.get(pos) else {
            return;
        };
        let g = &mut self.groups[self.active];
        let path = g.items[idx].path.clone();
        if !ctrl {
            self.selected.clear();
        }
        if shift {
            let from = g
                .state
                .anchor
                .as_ref()
                .and_then(|a| self.shown.iter().position(|n| &g.items[*n].path == a))
                .unwrap_or(pos);
            self.selected.extend(
                self.shown[pos.min(from)..=pos.max(from)]
                    .iter()
                    .map(|n| g.items[*n].path.clone()),
            );
        } else {
            if !ctrl || !self.selected.remove(&path) {
                self.selected.insert(path.clone());
            }
            g.state.anchor = Some(path.clone());
        }
        g.state.cursor = Some(path);
        g.state
            .scroll
            .scroll_to_item(pos / self.columns.max(1), ScrollStrategy::Nearest);
        self.error.clear();
        self.menu = None;
        cx.notify();
    }
    pub(super) fn cursor(&self) -> Option<usize> {
        let g = self.groups.get(self.active)?;
        let path = g.state.cursor.as_ref()?;
        self.shown.iter().position(|i| g.items[*i].path == *path)
    }
    pub(super) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get_mut(self.active) {
            g.state.cursor = None;
            g.state.anchor = None;
        }
        self.selected.clear();
        self.menu = None;
        cx.notify();
    }
    pub(super) fn navigate(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.groups.get_mut(self.active) else {
            return;
        };
        if !Path::new(&path).starts_with(Path::new(&g.root)) || data::same(&path, &g.path) {
            return;
        }
        let mut old = std::mem::take(&mut g.state);
        old.selected = std::mem::take(&mut self.selected);
        if Path::new(&path).starts_with(Path::new(&g.path)) {
            g.parents.push((g.path.clone(), old));
        } else if let Some(i) = g.parents.iter().position(|(p, _)| data::same(p, &path)) {
            g.state = g.parents.remove(i).1;
            g.parents.truncate(i);
        } else {
            g.parents.clear();
        }
        g.path = path;
        g.items.clear();
        g.issue.clear();
        g.seen = false;
        g.busy = false;
        self.activate(w, cx);
    }
    pub(super) fn up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(g) = self.groups.get(self.active)
            && !data::same(&g.path, &g.root)
            && let Some(parent) = Path::new(&g.path).parent()
        {
            self.navigate(parent.to_string_lossy().to_string(), w, cx)
        }
    }
    pub(super) fn edit_location(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(g) = self.groups.get(self.active) else {
            return;
        };
        self.editing = true;
        self.address_ticket += 1;
        self.error.clear();
        self.address.update(cx, |a, cx| {
            a.set_value(g.path.clone(), w, cx);
            a.focus(w, cx);
            a.select_all(w, cx);
        });
        cx.notify();
    }
    pub(super) fn submit_location(&mut self, text: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(group) = self.groups.get(self.active) else {
            return;
        };
        let current = group.path.clone();
        let root = group.root.clone();
        let scopes = self.roots.clone();
        self.address_ticket += 1;
        let generation = self.address_ticket;
        let typed = text.clone();
        let task = cx.background_spawn(async move {
            let raw = typed.trim().trim_matches('"');
            if raw.is_empty() {
                return None;
            }
            let target = Path::new(&current).join(raw);
            let path = crate::clean_path(&std::path::absolute(&target).ok()?);
            if !data::in_scope(&path, &scopes) || !Path::new(&path).is_dir() {
                return None;
            }
            let inside = Path::new(&path).starts_with(&root) && data::allowed(&path, &root);
            Some((path, inside))
        });
        cx.spawn_in(w, async move |this, cx| {
            let location = task.await;
            let _ = this.update_in(cx, |s, w, cx| {
                if !s.editing
                    || s.address_ticket != generation
                    || s.address.read(cx).value().as_ref() != text.as_str()
                {
                    return;
                }
                if let Some((path, inside)) = location {
                    s.editing = false;
                    s.focus.focus(w, cx);
                    if inside {
                        s.navigate(path, w, cx);
                    } else {
                        s.add_path(path, w, cx);
                    }
                } else {
                    s.error = t("请选择有效的文件夹。", "Choose an existing folder.").into();
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn add_path(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(i) = self.groups.iter().position(|g| data::same(&path, &g.root)) {
            self.switch(i, w, cx);
            if !data::same(&path, &self.groups[i].path) {
                self.navigate(path, w, cx);
            }
            return;
        }
        self.groups.push(Group::temporary(path));
        self.remember();
        self.active = self.groups.len() - 1;
        self.activate(w, cx);
    }
    pub(super) fn add(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.adding || self.starting {
            return;
        }
        let path = self
            .groups
            .get(self.active)
            .map(|g| g.path.clone())
            .unwrap_or_default();
        let roots = self.roots.clone();
        self.adding = true;
        let work = cx.background_spawn(async move { choose_folder(&path, &roots) });
        cx.spawn_in(w, async move |this, cx| {
            let result = work.await;
            let _ = this.update_in(cx, |s, w, cx| {
                s.adding = false;
                match result {
                    Ok(Some(dir)) => s.add_path(dir, w, cx),
                    Ok(None) => {}
                    Err(e) => s.error = e,
                }
                s.focus.focus(w, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn close_temporary(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.groups.get(self.active).is_some_and(|g| !g.saved) {
            return;
        }
        self.groups.remove(self.active);
        // Pending jobs are keyed by identity and index. Reissue shifted loads.
        for g in self.groups.iter_mut().skip(self.active) {
            g.busy = false;
            g.revision += 1;
        }
        self.selected.clear();
        self.shown.clear();
        if self.groups.is_empty() {
            self.active = 0;
            self.watch.set(vec![]);
            self.query.update(cx, |q, cx| q.set_value("", w, cx));
            w.set_window_title(t("原生映射窗口", "Native folder board"));
            self.focus.focus(w, cx);
        } else {
            self.active = self.active.min(self.groups.len() - 1);
            self.activate(w, cx);
        }
        cx.notify();
    }
    pub(super) fn say(&mut self, note: String, cx: &mut Context<Self>) {
        self.notice_id += 1;
        let id = self.notice_id;
        self.notice = note;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |s, cx| {
                if id == s.notice_id {
                    s.notice.clear();
                    cx.notify()
                }
            });
        })
        .detach();
    }
    pub(super) fn open_tasks(&mut self, closing: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.tasks_open = true;
        self.tasks
            .update(cx, |s, cx| s.open(closing, self.dark, w, cx));
        cx.notify();
    }
    pub(super) fn close_tasks(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.tasks_open = false;
        self.focus.focus(w, cx);
        cx.notify();
    }
    pub(super) fn transfer(
        &mut self,
        paths: Vec<String>,
        target: String,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        let roots = self.roots.clone();
        let source = paths.clone();
        let dest = target.clone();
        let task = tasks::Ticket::transfer(&paths, target, moving, move || {
            if !data::in_scope(&dest, &roots) || source.iter().any(|s| !data::in_scope(s, &roots)) {
                return Err(t(
                    "此文件夹不在映射范围内。",
                    "The folder is outside this mapping.",
                )
                .into());
            }
            files::transfer(&source, &dest, moving)
        });
        self.tasks.update(cx, |t, cx| t.enqueue(task, cx));
    }
    fn paste(&mut self, dest: String, cx: &mut Context<Self>) {
        let roots = self.roots.clone();
        let result = cx.background_spawn(async move {
            let (paths, moving, run) = files::paste_snapshot(&dest)?;
            if !data::in_scope(&dest, &roots) || paths.iter().any(|s| !data::in_scope(s, &roots)) {
                return Err(t(
                    "此文件夹不在映射范围内。",
                    "The folder is outside this mapping.",
                )
                .into());
            }
            Ok::<_, String>(tasks::Ticket::transfer(&paths, dest, moving, run))
        });
        cx.spawn(async move |this, cx| {
            let ticket = result.await;
            let _ = this.update(cx, |s, cx| {
                match ticket {
                    Ok(ticket) => s.tasks.update(cx, |t, cx| t.enqueue(ticket, cx)),
                    Err(e) => s.error = e,
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn background(
        &self,
        job: impl FnOnce() -> Result<(), String> + Send + 'static,
        note: &'static str,
        cx: &mut Context<Self>,
    ) {
        let run = cx.background_spawn(async move { job() });
        cx.spawn(async move |this, cx| {
            let result = run.await;
            let _ = this.update(cx, |s, cx| {
                match result {
                    Ok(()) if !note.is_empty() => s.say(note.to_string(), cx),
                    Err(e) => s.error = e,
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn action(&mut self, command: CommandId, w: &mut Window, cx: &mut Context<Self>) {
        use CommandId::*;
        self.menu = None;
        self.error.clear();
        cx.notify();
        match command {
            AddFolder => return self.add(w, cx),
            Tasks => return self.open_tasks(false, w, cx),
            Layout => {
                self.mode = (self.mode + 1) % 3;
                self.focus.focus(w, cx);
                return;
            }
            Reload => {
                self.art.refresh(cx);
                self.prime(cx);
                self.watch_refresh(w, cx);
                return;
            }
            _ => {}
        }
        let Some(g) = self.groups.get(self.active) else {
            return;
        };
        let current = self
            .cursor()
            .and_then(|p| g.items.get(self.shown[p]))
            .cloned();
        let dest = g.path.clone();
        let paths = self
            .shown
            .iter()
            .filter_map(|i| {
                let path = &g.items[*i].path;
                self.selected.contains(path).then_some(path.clone())
            })
            .collect::<Vec<_>>();
        let path = current
            .as_ref()
            .map(|i| i.path.clone())
            .unwrap_or_else(|| dest.clone());
        let roots = self.roots.clone();
        match command {
            Open if current.is_some_and(|i| i.dir) => self.navigate(path, w, cx),
            Open if !paths.is_empty() => {
                let owner = super::super::placement::hwnd(w).unwrap_or(0);
                let task = cx.background_spawn(async move {
                    if files::shortcut::is_link(Path::new(&path))
                        && let Some(dir) = crate::previews::linked_directory(Path::new(&path))
                    {
                        spawn_window(&dir, &roots, true).map(|_| false)
                    } else {
                        files::shortcut::open(&path, owner)
                    }
                });
                cx.spawn_in(w, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |s, w, cx| {
                        match result {
                            Ok(true) => s.watch_refresh(w, cx),
                            Err(e) => s.error = e,
                            Ok(false) => {}
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            OpenInTab => self.add_path(path, w, cx),
            OpenHere => self.background(move || spawn_window(&dest, &roots, true), "", cx),
            Preview => self.preview(w, cx),
            Locate => self.background(
                move || {
                    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
                    cmd.args(["--gpui", "--select", &path]);
                    for dir in roots {
                        cmd.arg("--index-root").arg(dir);
                    }
                    cmd.stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                },
                "",
                cx,
            ),
            Properties => self.background(move || files::show_properties(&path), "", cx),
            CopyPath => {
                let paths = if paths.is_empty() {
                    dest
                } else {
                    paths.join("\r\n")
                };
                self.background(
                    move || files::copy_text(&paths),
                    t("路径已复制", "Path copied"),
                    cx,
                );
            }
            Copy | Cut if !paths.is_empty() => {
                let cut = matches!(command, Cut);
                self.background(
                    move || files::copy_file_paths(&paths, cut),
                    t("完成", "Done"),
                    cx,
                );
            }
            ToShelf if !paths.is_empty() => self.background(
                move || crate::shelf::request(&json!({"action":"add","paths":paths})).map(drop),
                t("已加入暂存", "Added to shelf"),
                cx,
            ),
            Paste => self.paste(dest, cx),
            _ => {}
        }
    }
    pub(super) fn preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(cursor) = self.cursor() else { return };
        let g = &self.groups[self.active];
        let subset = self.selected.len() > 1;
        let sequence: Vec<_> = self
            .shown
            .iter()
            .enumerate()
            .filter_map(|(n, i)| {
                (!subset || self.selected.contains(&g.items[*i].path)).then_some(n)
            })
            .collect();
        let pos = sequence.iter().position(|n| *n == cursor).unwrap_or(0);
        let Some(i) = sequence.get(pos) else { return };
        let row = g.items[self.shown[*i]].row();
        self.focus.focus(w, cx);
        let view = cx.new(|cx| {
            let mut view = Inspector::new_full(self.dark, self.roots.clone(), cx);
            view.begin_full(row, None, self.autoplay, cx);
            view
        });
        self.preview = Some(Preview {
            view,
            sequence,
            first: pos,
            pos,
        });
        cx.notify();
    }
    pub(super) fn preview_to(&mut self, next: usize, cx: &mut Context<Self>) {
        let Some(p) = &mut self.preview else { return };
        let Some(n) = p.sequence.get(next).and_then(|n| self.shown.get(*n)) else {
            return;
        };
        let Some(item) = self.groups[self.active].items.get(*n) else {
            return;
        };
        p.pos = next;
        p.view.update(cx, |i, cx| i.show(Some(item.row()), 1, cx));
        cx.notify();
    }
    pub(super) fn dismiss(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.preview.take() {
            p.view.update(cx, |i, cx| i.show(None, 0, cx));
            if p.first != p.pos && self.selected.len() <= 1 {
                self.select_pos(p.sequence[p.pos], false, false, cx)
            }
        }
        self.focus.focus(w, cx);
        if self.groups.get(self.active).is_some_and(|g| g.dirty) {
            self.load_group(self.active, cx);
        }
        cx.notify();
    }
    pub(super) fn keyboard(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        use CommandId::*;
        let key = e.keystroke.key.as_str();
        if self.tasks_open {
            self.tasks.update(cx, |t, cx| t.key(e, cx));
            return;
        }
        if let Some(p) = &self.preview {
            let Some(event) = p.view.read(cx).preview_event(e, w, cx) else {
                return;
            };
            let e = event.as_ref();
            let key = e.keystroke.key.as_str();
            if p.view.update(cx, |i, cx| i.full_key(e, w, cx)) {
                return;
            }
            match key {
                "left" | "up" => self.preview_to(p.pos.saturating_sub(1), cx),
                "right" | "down" => self.preview_to(p.pos + 1, cx),
                "home" => self.preview_to(0, cx),
                "end" => self.preview_to(p.sequence.len() - 1, cx),
                "space" | "escape" if !e.is_held => self.dismiss(w, cx),
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        if self.menu.is_some() {
            if key == "escape" {
                self.menu = None;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if key == "escape" && cx.stop_active_drag(w) {
            cx.stop_propagation();
            return;
        }
        let list = !self.editing && !self.query.read(cx).focus_handle(cx).is_focused(w);
        let Some(mapped) = keys::browser(e, cx, "", list, false) else {
            return;
        };
        let e = mapped.as_ref();
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        if (key == "l" && m.control) || (key == "d" && m.alt) || key == "f4" && !m.alt && !m.control
        {
            self.edit_location(w, cx);
            cx.stop_propagation();
            return;
        }
        if self.editing && self.address.read(cx).focus_handle(cx).is_focused(w) {
            if key == "escape" {
                self.editing = false;
                self.address_ticket += 1;
                self.error.clear();
                self.focus.focus(w, cx);
                cx.notify();
                cx.stop_propagation();
            }
            return;
        }
        let input = self.query.read(cx).focus_handle(cx).is_focused(w);
        if input && key != "escape" && key != "down" && !(m.control && matches!(key, "f" | "tab")) {
            return;
        }
        let n = self.groups.len();
        let count = self.shown.len();
        match (key, m.control, m.alt) {
            ("escape", _, _) => {
                if !self.query.read(cx).value().is_empty() {
                    // set_value intentionally suppresses gpui-component Change.
                    self.query.update(cx, |q, cx| q.set_value("", w, cx));
                    self.apply_query(String::new(), cx);
                } else {
                    self.clear_selection(cx);
                }
                self.focus.focus(w, cx);
            }
            ("f", true, false) => self.query.update(cx, |q, cx| {
                q.focus(w, cx);
                q.select_all(w, cx);
            }),
            ("tab", true, false) if n > 1 => {
                self.switch((self.active + if m.shift { n - 1 } else { 1 }) % n, w, cx)
            }
            ("pageup" | "pagedown", true, false) if self.sets.len() > 1 => {
                let len = self.sets.len();
                self.switch_set(
                    (self.current + if key == "pageup" { len - 1 } else { 1 }) % len,
                    w,
                    cx,
                )
            }
            ("t", true, false) if !e.is_held => self.action(AddFolder, w, cx),
            ("w", true, false) if !e.is_held => self.close_temporary(w, cx),
            ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9", true, false) if n > 0 => self
                .switch(
                    if key == "9" {
                        n - 1
                    } else {
                        key.parse::<usize>().unwrap() - 1
                    },
                    w,
                    cx,
                ),
            ("a", true, false) if n > 0 => {
                let g = &mut self.groups[self.active];
                self.selected = self
                    .shown
                    .iter()
                    .map(|i| g.items[*i].path.clone())
                    .collect();
                if let Some(&i) = self.shown.first() {
                    g.state.cursor = Some(g.items[i].path.clone());
                }
                cx.notify();
            }
            ("c", true, false) => self.action(if m.shift { CopyPath } else { Copy }, w, cx),
            ("x", true, false) => self.action(Cut, w, cx),
            ("v", true, false) => self.action(Paste, w, cx),
            ("f5", false, false) if !e.is_held => self.action(Reload, w, cx),
            ("f7", false, false) if !e.is_held => self.action(Layout, w, cx),
            ("f12", false, false) if !e.is_held => self.action(Tasks, w, cx),
            ("backspace", false, false) | ("up" | "left", false, true) => self.up(w, cx),
            ("space", false, false) if !e.is_held => self.action(Preview, w, cx),
            ("enter", false, true) if !e.is_held => self.action(Properties, w, cx),
            ("enter", true, false) if !e.is_held => self.action(Locate, w, cx),
            ("enter", false, false) if !e.is_held => self.action(Open, w, cx),
            (
                "left" | "right" | "down" | "up" | "home" | "end" | "pageup" | "pagedown",
                false,
                false,
            ) if count > 0 => {
                let cols = self.columns.max(1);
                let pos = if input {
                    0
                } else if let Some(i) = self.cursor() {
                    match key {
                        "left" => i.saturating_sub(1),
                        "right" => i + 1,
                        "up" => i.saturating_sub(cols),
                        "down" => i + cols,
                        "pageup" => i.saturating_sub(cols * 4),
                        "pagedown" => i + cols * 4,
                        "home" => 0,
                        _ => count - 1,
                    }
                } else if key == "end" {
                    count - 1
                } else {
                    0
                };
                self.focus.focus(w, cx);
                self.select_pos(pos.min(count - 1), false, m.shift, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}
