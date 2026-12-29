//! Immutable review sheets. A stale response cannot enable the Apply button.
mod rename;
use super::{
    appearance::{BODY, LINE, META},
    view::{Palette, action, field as input_field, glyph},
    *,
};
use gpui_component::tooltip::Tooltip;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    os::windows::fs::MetadataExt,
};

#[derive(PartialEq, Eq)]
struct Stamp {
    id: Option<files::identity::Identity>,
    created: u64,
    modified: u64,
    size: u64,
    flags: u32,
}
fn stamp(path: &Path) -> Result<Stamp, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    Ok(Stamp {
        id: files::identity::inspect(path),
        created: meta.creation_time(),
        modified: meta.last_write_time(),
        size: meta.file_size(),
        flags: meta.file_attributes(),
    })
}
fn changed() -> String {
    t(
        "项目或所在文件夹已变更，本次操作已停止。",
        "The item or its folder changed. No action taken.",
    )
    .into()
}

#[derive(PartialEq, Eq)]
struct Contents {
    folder: String,
    root: Stamp,
    parent: Stamp,
    items: Vec<(String, Stamp, bool)>,
}
impl Contents {
    fn capture(path: &str) -> Result<Self, String> {
        let dir = Path::new(path);
        files::ensure_literal_path(dir)?;
        let parent = dir.parent().ok_or_else(changed)?;
        let root = stamp(dir)?;
        // Match dissolve's own refusal to traverse junctions or symlinks.
        if !dir.is_absolute() || root.flags & 0x10 == 0 || root.flags & 0x400 != 0 {
            return Err(t(
                "请选择普通文件夹。解散操作不会进入目录链接或挂载点。",
                "Select a regular folder. Directory links and mount points cannot be dissolved.",
            )
            .into());
        }
        let parent_stamp = stamp(parent)?;
        let mut items = Vec::new();
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let child = entry.map_err(|e| e.to_string())?;
            let name = child.file_name().into_string().map_err(|_| changed())?;
            files::ensure_literal_path(Path::new(&name))?;
            let collision = match fs::symlink_metadata(parent.join(&name)) {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(e.to_string()),
            };
            items.push((name, stamp(&child.path())?, collision));
        }
        items.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        if stamp(dir)? != root || stamp(parent)? != parent_stamp {
            return Err(changed());
        }
        Ok(Self {
            folder: path.into(),
            root,
            parent: parent_stamp,
            items,
        })
    }
    fn apply(&self) -> Result<Vec<String>, String> {
        if &Self::capture(&self.folder)? != self {
            return Err(changed());
        }
        let out = files::dissolve(&self.folder)?;
        if !out.source_removed || out.error.is_some() {
            return Err(format!(
                "{} / {}  ·  {}",
                out.moved,
                self.items.len(),
                out.error.as_deref().unwrap_or_else(|| t(
                    "操作已取消或未全部完成。",
                    "The operation was cancelled or only partially completed."
                ))
            ));
        }
        self.verified_outputs(out.published)
    }
    fn verified_outputs(&self, published: Vec<std::ffi::OsString>) -> Result<Vec<String>, String> {
        // Inspect only the names actually committed, including collision
        // suffixes. A replaced output must not appear selected after refresh.
        let mut ids: HashSet<_> = self
            .items
            .iter()
            .filter_map(|(_, m, _)| m.id.map(|id| id.fingerprint()))
            .collect();
        let parent = Path::new(&self.folder).parent().ok_or_else(changed)?;
        let mut outputs = Vec::new();
        for name in published {
            if ids.is_empty() {
                break;
            }
            let path = parent.join(name);
            if let Some(id) = files::identity::inspect(&path)
                && ids.remove(&id.fingerprint())
            {
                outputs.push(crate::clean_path(&path));
            }
        }
        Ok(outputs)
    }
}

enum Plan {
    Rename(Value),
    Dissolve(Contents),
}
struct Line {
    old: String,
    proposed: String,
    dir: bool,
    issue: Option<String>,
}
struct Report {
    lines: Vec<Line>,
    plan: Option<Plan>,
    summary: String,
}
impl Report {
    fn next_issue(&self, cursor: Option<usize>, reverse: bool) -> Option<usize> {
        let n = self.lines.len();
        (0..n)
            .map(|step| {
                if reverse {
                    (cursor.unwrap_or(n) + n - step - 1) % n
                } else {
                    (cursor.map_or(0, |v| v + 1) + step) % n
                }
            })
            .find(|&i| self.lines[i].issue.is_some())
    }
}
fn inspect(paths: Vec<String>, dissolve: bool, mut request: Value) -> Result<Report, String> {
    if dissolve {
        let [path] = paths.as_slice() else {
            return Err(changed());
        };
        let contents = Contents::capture(path)?;
        let numbered = contents.items.iter().filter(|x| x.2).count();
        let lines = contents
            .items
            .iter()
            .map(|(name, _, conflict)| Line {
                old: name.clone(),
                proposed: String::new(),
                dir: false,
                issue: conflict
                    .then(|| t("同名，自动编号", "Numbered to avoid a conflict").to_owned()),
            })
            .collect();
        let summary = format!(
            "{} {}   ·   {} {}",
            contents.items.len(),
            t("项", "items"),
            t("同名", "Conflicts"),
            numbered
        );
        return Ok(Report {
            lines,
            plan: Some(Plan::Dissolve(contents)),
            summary,
        });
    }
    request["paths"] = json!(paths);
    let preview = crate::batch_rename::preview(&request)?;
    let mut lines = Vec::new();
    for row in preview["rows"].as_array().ok_or_else(changed)? {
        lines.push(Line {
            old: row["oldName"].as_str().unwrap_or_default().to_owned(),
            dir: row["directory"].as_bool().unwrap_or(false),
            proposed: row["newName"].as_str().unwrap_or_default().to_owned(),
            issue: row["error"].as_str().map(str::to_owned),
        });
    }
    let plan = if preview["token"].is_string() {
        request["token"] = preview["token"].clone();
        Some(Plan::Rename(request))
    } else {
        None
    };
    let summary = format!(
        "{} {}   ·   {} {}",
        t("更改", "Changes"),
        preview["changed"],
        t("冲突", "Conflicts"),
        preview["errors"]
    );
    Ok(Report {
        lines,
        plan,
        summary,
    })
}
struct Applied {
    paths: Vec<String>,
    renamed: Vec<usize>,
    undoable: bool,
}
fn execute(plan: Plan) -> Result<Applied, String> {
    match plan {
        Plan::Dissolve(c) => c.apply().map(|paths| Applied {
            paths,
            renamed: vec![],
            undoable: false,
        }),
        Plan::Rename(args) => {
            let out = crate::batch_rename::apply(&args)?;
            if out["applied"] != true {
                return Err(crate::batch_rename::failure_message(&out));
            }
            Ok(Applied {
                paths: crate::strings(&out, "paths")?,
                undoable: out["undoable"] == true,
                renamed: serde_json::from_value(out["sourceIndices"].clone()).unwrap_or_default(),
            })
        }
    }
}

pub(super) struct State {
    fields: Vec<Entity<InputState>>,
    exceptions: BTreeMap<usize, String>,
    edit: Option<(usize, Entity<InputState>)>,
    paths: Vec<String>,
    serial: u64,
    check: Option<Task<()>>,
    preview: Option<Report>,
    error: String,
    running: bool,
    dissolve: bool,
    numbering: usize,
    preserve: bool,
    sensitive: bool,
    scroll: UniformListScrollHandle,
    review: rename::Review,
}
impl State {
    fn controls(w: &mut Window, cx: &mut Context<Browser>) -> Vec<Entity<InputState>> {
        [
            t("添加到开头", "Add at the start"),
            t("添加到末尾", "Add at the end"),
            t("要查找的文字", "Text to find"),
            t("留空则删除", "Leave blank to remove"),
            "",
            "",
        ]
        .into_iter()
        .map(|hint| {
            let input = cx.new(|cx| InputState::new(w, cx).placeholder(hint));
            cx.subscribe_in(&input, w, |s, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change)
                    && s.bulk.modal()
                    && !s.bulk.running
                    && !s.bulk.dissolve
                {
                    s.inspect_bulk(cx);
                }
            })
            .detach();
            input
        })
        .collect()
    }
    pub(super) fn new(_: &mut Window, cx: &mut Context<Browser>) -> Self {
        Self {
            fields: vec![],
            exceptions: BTreeMap::new(),
            edit: None,
            paths: vec![],
            serial: 0,
            check: None,
            preview: None,
            error: String::new(),
            running: false,
            dissolve: false,
            numbering: 0,
            preserve: true,
            sensitive: false,
            scroll: UniformListScrollHandle::new(),
            review: rename::Review::new(cx),
        }
    }
    pub(super) fn modal(&self) -> bool {
        !self.paths.is_empty()
    }
    pub(super) fn active(&self) -> bool {
        self.running
    }
    fn rules(&self, cx: &App) -> Result<Value, String> {
        if self.dissolve {
            return Ok(Value::Null);
        }
        let value = |i: usize| self.fields[i].read(cx).value().to_string();
        let (first, digits) = if self.numbering == 0 {
            (1, 3)
        } else {
            let first = value(4).parse::<u32>().ok();
            let digits = value(5).parse::<u8>().ok().filter(|v| (1..=9).contains(v));
            first.zip(digits).ok_or(t(
                "请输入有效的起始编号和位数。",
                "Enter a valid starting number and digit count.",
            ))?
        };
        let numbering = ["none", "append", "replace"][self.numbering];
        Ok(json!({
            "rules":{
                "prefix":value(0),"suffix":value(1),"find":value(2),"replace":value(3),
                "preserveExtension":self.preserve,"matchCase":self.sensitive,
                "first":first,"digits":digits,"numbering":numbering
            },
            "overrides":self.exceptions
        }))
    }
}

impl Browser {
    pub(super) fn start_bulk(&mut self, dissolve: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.modal()
            || self.ops.active()
            || self.creating
            || self.session.mode != Mode::Browse
            || self.source == "shelf"
        {
            return;
        }
        let paths: Vec<_> = self
            .shown
            .iter()
            .filter(|i| self.selected.contains(*i))
            .map(|&i| self.rows[i].path.clone())
            .collect();
        if paths.is_empty() || (dissolve && paths.len() != 1) {
            return;
        }
        if !dissolve && self.bulk.fields.is_empty() {
            self.bulk.fields = State::controls(w, cx);
        }
        self.bulk.edit = None;
        self.bulk.exceptions.clear();
        for (f, initial) in self.bulk.fields.iter().zip(["", "", "", "", "1", "3"]) {
            f.update(cx, |s, cx| s.set_value(initial, w, cx));
        }
        self.bulk.paths = paths;
        self.bulk.scroll = UniformListScrollHandle::new();
        self.bulk.review = rename::Review::new(cx);
        self.bulk.review.configure(&self.bulk.paths);
        self.bulk.dissolve = dissolve;
        self.bulk.numbering = 0;
        self.bulk.preserve = true;
        self.bulk.sensitive = false;
        self.inspect_bulk(cx);
        if dissolve {
            self.focus.focus(w, cx);
        } else {
            self.focus_input(&self.bulk.fields[0], w, cx);
        }
    }
    fn inspect_bulk(&mut self, cx: &mut Context<Self>) {
        if !self.bulk.modal() || self.bulk.running {
            return;
        }
        // Keep the last reviewed names on screen while typing. Invalidate the
        // commit token immediately, including throughout the debounce period.
        if self.bulk.dissolve {
            self.bulk.preview = None;
        } else {
            self.bulk.review.pending = true;
            if let Some(report) = &mut self.bulk.preview {
                report.plan = None;
            }
        }
        self.bulk.error.clear();
        self.bulk.serial = self.bulk.serial.wrapping_add(1);
        let serial = self.bulk.serial;
        cx.notify();
        // Drop superseded debounce timers. A check already in progress is
        // also guarded by the serial and can never publish an obsolete plan.
        self.bulk.check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(130))
                .await;
            let Ok(Some((paths, dissolve, rules))) = this.read_with(cx, |b, cx| {
                (b.bulk.serial == serial && b.bulk.modal())
                    .then(|| (b.bulk.paths.clone(), b.bulk.dissolve, b.bulk.rules(cx)))
            }) else {
                return;
            };
            let result = cx
                .background_executor()
                .spawn(async move { inspect(paths, dissolve, rules?) })
                .await;
            let _ = this.update(cx, |b, cx| {
                if !b.bulk.modal() || b.bulk.serial != serial {
                    return;
                }
                b.bulk.review.pending = false;
                match result {
                    Ok(report) => {
                        if !dissolve {
                            b.bulk.review.refresh(&report);
                        }
                        b.bulk.preview = Some(report);
                    }
                    Err(error) => b.bulk.error = error,
                }
                cx.notify();
            });
        }));
    }
    fn close_bulk(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.running {
            return;
        }
        self.bulk.check = None;
        self.bulk.paths.clear();
        self.bulk.review = rename::Review::new(cx);
        self.bulk.fields.clear();
        self.bulk.exceptions.clear();
        self.bulk.edit = None;
        self.bulk.preview = None;
        self.bulk.error.clear();
        self.focus.focus(w, cx);
        cx.notify();
    }
    fn apply_bulk(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.running || self.bulk.edit.is_some() || self.bulk.review.pending {
            return;
        }
        let Ok(now) = self.bulk.rules(cx) else {
            self.inspect_bulk(cx);
            return;
        };
        let Some(plan) = self.bulk.preview.as_mut().and_then(|r| r.plan.take()) else {
            return;
        };
        if let Plan::Rename(request) = &plan
            && (now["rules"] != request["rules"] || now["overrides"] != request["overrides"])
        {
            self.inspect_bulk(cx);
            return;
        }
        self.bulk.running = true;
        self.focus.focus(w, cx);
        cx.notify();
        let task = cx.background_executor().spawn(async move { execute(plan) });
        cx.spawn_in(w, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |b, w, cx| {
                b.bulk.running = false;
                match result {
                    Ok(Applied {
                        paths,
                        renamed,
                        undoable,
                    }) => {
                        if b.source == "search"
                            && !renamed.is_empty()
                            && renamed.len() == paths.len()
                        {
                            let original = std::mem::take(&mut b.bulk.paths);
                            b.committed_search_renames(renamed.iter().zip(&paths).filter_map(
                                |(&idx, path)| Some((original.get(idx)?.as_str(), path.as_str())),
                            ));
                        }
                        let is_batch = !b.bulk.dissolve;
                        let text = if is_batch {
                            let n = paths.len();
                            let mut text = if n == 1 && crate::i18n::tag() == "en" {
                                "Renamed 1 item".to_owned()
                            } else {
                                crate::i18n::fmt!("已重命名 {n} 项","Renamed {n} items";n)
                            };
                            if undoable {
                                journal::replay_hint(&mut text, false, cx);
                            } else {
                                text.push_str("  ·  ");
                                text.push_str(t(
                                    "此批次无法安全撤销",
                                    "This batch cannot be undone safely",
                                ));
                            }
                            text
                        } else {
                            t("完成", "Done").to_owned()
                        };
                        b.close_bulk(w, cx);
                        b.notify_operation(text, is_batch && !undoable, cx);
                        if paths.is_empty() {
                            cx.emit(PaneEvent::Refresh);
                        } else {
                            cx.emit(PaneEvent::Reveal(paths));
                        }
                    }
                    Err(err) => {
                        b.bulk.error = err;
                        cx.emit(PaneEvent::Refresh);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
    pub(super) fn bulk_key(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.bulk.modal() {
            return false;
        }
        if !self.bulk.dissolve {
            self.rename_key(e, w, cx);
        } else if e.keystroke.key == "escape" {
            self.close_bulk(w, cx);
            cx.stop_propagation();
        } else if self.bulk.running || e.keystroke.key == "enter" {
            cx.stop_propagation();
        }
        true
    }
    fn edit_exception(&mut self, index: usize, w: &mut Window, cx: &mut Context<Self>) {
        if self.bulk.running
            || self.bulk.dissolve
            || self.bulk.edit.is_some()
            || self.bulk.review.pending
            || !self.bulk.error.is_empty()
        {
            return;
        }
        let Some(line) = self.bulk.preview.as_ref().and_then(|r| r.lines.get(index)) else {
            return;
        };
        let proposed = line.proposed.clone();
        let end = ops::name_parts(&proposed, line.dir || !self.bulk.preserve);
        self.bulk.review.select(index);
        let field = cx.new(|cx| InputState::new(w, cx).default_value(proposed));
        cx.subscribe_in(&field, w, |s, _, event: &InputEvent, w, cx| match event {
            InputEvent::PressEnter { .. } => s.finish_exception(false, w, cx),
            InputEvent::Change => {
                if let Some((index, _)) = &s.bulk.edit {
                    s.bulk.review.invalidate_row(*index);
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        field.update(cx, |input, cx| {
            input.focus(w, cx);
            input.set_selected_range(0..end, cx);
        });
        self.bulk.edit = Some((index, field));
        cx.notify();
    }
    fn edit_error(&self, cx: &App) -> Option<String> {
        let (index, field) = self.bulk.edit.as_ref()?;
        let parent = Path::new(self.bulk.paths.get(*index)?).parent()?;
        files::child_path(parent, &field.read(cx).value()).err()
    }
    fn finish_exception(&mut self, reset: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !reset && self.edit_error(cx).is_some() {
            return;
        }
        let Some((index, field)) = self.bulk.edit.take() else {
            return;
        };
        if reset {
            self.bulk.exceptions.remove(&index);
        } else {
            let value = field.read(cx).value().to_string();
            if self
                .bulk
                .preview
                .as_ref()
                .and_then(|r| r.lines.get(index))
                .is_some_and(|line| line.proposed == value)
            {
                // Confirming an untouched row must not pin it to outdated rules.
                self.bulk.review.list_focus.focus(w, cx);
                cx.notify();
                return;
            }
            self.bulk.exceptions.insert(index, value);
        }
        self.bulk.review.list_focus.focus(w, cx);
        self.inspect_bulk(cx);
    }
    pub(super) fn bulk_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.bulk.modal() {
            return None;
        }
        let p = Palette::new(self.session.dark);
        if !self.bulk.dissolve {
            return Some(self.rename_overlay(p, w, cx));
        }
        let active = self.bulk.running;
        let ready = !active && self.bulk.preview.as_ref().is_some_and(|r| r.plan.is_some());
        let path = self.bulk.paths.first().cloned().unwrap_or_default();
        let parent = Path::new(&path)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let mut panel = div().w(px(640.)).h(px(396.)).p_4().gap_2().flex().flex_col()
            .bg(p.bg).text_color(p.ink).text_size(px(META)).line_height(px(18.)).rounded_lg().shadow_lg()
            .child(div().flex().items_center().justify_between()
                .child(div().text_size(px(16.)).line_height(px(22.)).font_weight(FontWeight::SEMIBOLD)
                    .child(t("解散文件夹","Dissolve folder")))
                .child(div().text_color(p.dim).child(self.bulk.preview.as_ref().map(|r| r.summary.clone()).unwrap_or_default())))
            .child(div().text_color(p.dim).truncate().child(path))
            .child(div().rounded_md().bg(p.group).p_2().flex().flex_col().gap_1()
                .child(t("全部内容将移到上一级，包括隐藏项目。重名时自动编号，清空后移除原文件夹。","Move all contents, including hidden items, up one level. Duplicates are numbered. The empty folder is then removed."))
                .child(div().text_color(p.active).truncate().child(format!("→ {parent}"))));
        let title = div()
            .px_2()
            .flex()
            .h(px(23.))
            .items_center()
            .text_color(p.dim)
            .bg(p.chrome)
            .child(div().flex_1().child(t("内容", "Contents")))
            .child(div().flex_1().child(t("状态", "Status")));
        let mut list = div()
            .flex_1()
            .min_h_0()
            .border_1()
            .border_color(p.divider)
            .rounded_md()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(title);
        let count = self.bulk.preview.as_ref().map_or(0, |r| r.lines.len());
        if count == 0 {
            let label = if self.bulk.preview.is_some() {
                t("空文件夹", "Empty folder")
            } else if self.bulk.error.is_empty() {
                t("正在检查所选项目…", "Checking selected items…")
            } else {
                ""
            };
            list = list.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(p.dim)
                    .child(label),
            );
        } else {
            let rows = uniform_list(
                "bulk-list",
                count,
                cx.processor(move |s, range: std::ops::Range<usize>, _, _| {
                    range
                        .filter_map(|index| {
                            let line = s.bulk.preview.as_ref()?.lines.get(index)?;
                            let detail = line.old.clone();
                            Some(
                                div()
                                    .id(("bulk-entry", index))
                                    .flex()
                                    .items_center()
                                    .px_2()
                                    .h(px(24.))
                                    .text_size(px(BODY))
                                    .line_height(px(LINE))
                                    .w_full()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .pr_2()
                                            .truncate()
                                            .child(line.old.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(if line.issue.is_some() {
                                                p.warning
                                            } else {
                                                p.dim
                                            })
                                            .child(
                                                line.issue.as_ref().unwrap_or(&line.old).clone(),
                                            ),
                                    )
                                    .tooltip(move |w, cx| {
                                        Tooltip::new(detail.clone()).build(w, cx)
                                    }),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .w_full()
            .flex_1()
            .min_h_0()
            .track_scroll(&self.bulk.scroll);
            list = list.child(rows);
        }
        panel = panel.child(list).child(self.bulk_footer(p, ready, cx));
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000065))
                .occlude()
                .child(panel)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Contents, execute, files, fs, inspect};
    use serde_json::json;
    #[test]
    fn dissolve_reveals_only_verified_destinations_and_never_rescans_for_replacements() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("source");
        fs::create_dir(&dir).unwrap();
        let existing = root.path().join("a.txt");
        fs::write(&existing, "existing").unwrap();
        fs::write(dir.join("a.txt"), "moved").unwrap();
        let snapshot = Contents::capture(dir.to_str().unwrap()).unwrap();
        let target = root.path().join("a (2).txt");
        assert_eq!(snapshot.apply().unwrap(), [crate::clean_path(&target)]);
        fs::rename(&target, root.path().join("elsewhere")).unwrap();
        fs::write(&target, "replacement").unwrap();
        assert!(
            snapshot
                .verified_outputs(vec!["a (2).txt".into()])
                .unwrap()
                .is_empty()
        );
        assert_eq!(fs::read_to_string(&existing).unwrap(), "existing");
    }
    #[test]
    fn conflict_jump_wraps_in_both_directions_and_reports_utf16_units() {
        let root = tempfile::tempdir().unwrap();
        let paths = ["a.txt", "b", "c.txt"].map(|name| {
            let p = root.path().join(name);
            fs::write(&p, "test").unwrap();
            p.display().to_string()
        });
        let prefix = "x".repeat(252);
        let report = inspect(paths.to_vec(), false, json!({"rules":{"prefix":prefix}})).unwrap();
        assert!(report.plan.is_none());
        assert!(
            report.lines[0]
                .issue
                .as_deref()
                .unwrap()
                .contains("257/255")
        );
        assert_eq!(report.next_issue(None, false), Some(0));
        assert_eq!(report.next_issue(Some(0), false), Some(2));
        assert_eq!(report.next_issue(Some(2), false), Some(0));
        assert_eq!(report.next_issue(None, true), Some(2));
        assert_eq!(report.next_issue(Some(0), true), Some(2));
    }
    #[test]
    fn changed_items_require_another_review() {
        let r = tempfile::tempdir().unwrap();
        let path = r.path().join("demo");
        std::fs::create_dir(&path).unwrap();
        let original = path.join("saved.txt");
        std::fs::write(&original, b"one").unwrap();
        let snapshot = Contents::capture(path.to_str().unwrap()).unwrap();
        std::fs::write(path.join("new.txt"), b"two").unwrap();
        assert!(snapshot.apply().is_err());
        assert!(original.exists());
    }
    #[test]
    fn rename_conflict_disables_the_apply_action() {
        let _serial = files::HISTORY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let r = tempfile::tempdir().unwrap();
        let a = r.path().join("a.txt");
        let b = r.path().join("b.txt");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let paths = vec![a.display().to_string(), b.display().to_string()];
        let plan = inspect(
            paths.clone(),
            false,
            json!({"rules":{"find":"a","replace":"b"}}),
        )
        .unwrap();
        assert!(plan.plan.is_none());
        let manual = inspect(
            paths.clone(),
            false,
            json!({"rules":{"find":"a","replace":"b"},"overrides":{"0":"立即交付.txt"}}),
        )
        .unwrap();
        assert_eq!(manual.lines[0].proposed, "立即交付.txt");
        assert!(manual.plan.is_some());
        let plan = inspect(paths, false, json!({"rules":{"prefix":"交付-"}}))
            .unwrap()
            .plan
            .unwrap();
        std::fs::write(r.path().join("交付-a.txt"), b"unrelated").unwrap();
        assert!(execute(plan).is_err());
        assert_eq!(std::fs::read(a).unwrap(), b"a");
    }

    #[test]
    fn review_retains_full_suggestion_error_and_directory_identity() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("Images.2026");
        let file = dir.path().join("report.txt");
        fs::create_dir(&folder).unwrap();
        fs::write(&file, b"original").unwrap();
        let names = [&folder, &file].map(|p| p.display().to_string());
        let report = inspect(names.to_vec(), false, json!({"rules":{"suffix":"-v2"}})).unwrap();
        assert!(report.lines[0].dir);
        assert!(!report.lines[1].dir);
        assert_eq!(report.lines[0].proposed, "Images.2026-v2");
        assert_eq!(report.lines[1].proposed, "report-v2.txt");
        let report = inspect(
            names.to_vec(),
            false,
            json!({"overrides":{"1":"Images.2026"}}),
        )
        .unwrap();
        assert!(report.plan.is_none());
        assert!(report.lines[1].issue.is_some());
        assert_eq!(report.lines[1].proposed, "Images.2026");
        assert_eq!(fs::read(file).unwrap(), b"original");
    }
}
