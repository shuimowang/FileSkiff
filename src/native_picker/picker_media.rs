//! Media in an Open dialog shares the workspace thumbnail pool. External
//! drops select references only. They never start a transfer or confirm.
use super::{appearance::Palette, *};
use std::os::windows::fs::MetadataExt;

const MAX_SEQUENCE: usize = 512; // desktop_look's bounded private pipe
const SCAN: usize = MAX_SEQUENCE * 4;

fn media(row: &Row) -> bool {
    !row.dir && crate::thumbnails::supports_name(Path::new(&row.name))
}

// Preserve display order and centre a bounded preview on the current item.
// A sparse search or a very large directory must not turn Space into a full
// scan. A preview of an unrelated document remains a one-item request.
fn sequence<'a>(
    rows: &'a [Row],
    shown: &[usize],
    selected: &BTreeSet<usize>,
    cursor: usize,
) -> Option<(Vec<&'a Row>, usize)> {
    let id = *shown.get(cursor)?;
    let current = rows.get(id)?;
    if !media(current) {
        return Some((vec![current], 0));
    }
    let multi = selected.len() > 1;
    let sample = |index: &usize| {
        if multi && !selected.contains(index) {
            return None;
        }
        rows.get(*index).filter(|row| media(row))
    };
    let previous = shown[..cursor]
        .iter()
        .rev()
        .take(SCAN)
        .filter_map(sample)
        .take(MAX_SEQUENCE - 1)
        .collect::<Vec<_>>();
    let following = shown[cursor + 1..]
        .iter()
        .take(SCAN)
        .filter_map(sample)
        .take(MAX_SEQUENCE - 1)
        .collect::<Vec<_>>();
    let before = previous
        .len()
        .min((MAX_SEQUENCE / 2).max(MAX_SEQUENCE - 1 - following.len()));
    let items = previous
        .into_iter()
        .take(before)
        .rev()
        .chain(std::iter::once(current))
        .chain(following)
        .take(MAX_SEQUENCE)
        .collect();
    Some((items, before))
}

fn invalid() -> String {
    t("文件路径无效。", "Invalid file path.").to_owned()
}

// Reject an entire invalid batch. The normal picker submission checks every
// path again at confirmation time. Never interpret a dropped name as input
// syntax or follow shortcuts on behalf of a file-picking application.
fn validate_drop(
    selected: Vec<PathBuf>,
    picker: &Picker,
    roots: &[String],
) -> Result<Vec<String>, String> {
    let mut paths = Vec::with_capacity(selected.len());
    let mut budget = 1024 * 1024usize;
    for path in selected {
        let text = path.to_str().ok_or_else(invalid)?;
        budget = budget.checked_sub(text.len()).ok_or_else(invalid)?;
        if !data::in_scope(text, roots) {
            return Err(invalid());
        }
        files::ensure_literal_path(&path)?;
        let path = picker::absolute(text)?;
        let value = path.to_str().ok_or_else(invalid)?;
        if !data::in_scope(value, roots) || files::staging::writing(value) {
            return Err(invalid());
        }
        if !picker.matches(value) {
            return Err(t(
                "文件类型不符合当前筛选条件。",
                "The file type does not match the current filter.",
            )
            .into());
        }
        let meta = path
            .symlink_metadata()
            .map_err(|e| format!("{value} · {e}"))?;
        if !meta.is_file() || !crate::thumbnails::resident(meta.file_attributes()) {
            return Err(invalid());
        }
        if !roots.is_empty() {
            let actual = path.canonicalize().map_err(|_| invalid())?;
            if !data::in_scope(&crate::clean_path(&actual), roots) {
                return Err(invalid());
            }
        }
        paths.push(value.to_owned());
    }
    // Use the same case-sensitive identity collision handling, duplicate and
    // cardinality checks as a manual submission, without finishing the picker.
    let result = picker.submit(&json!({"paths":paths}))?;
    crate::strings(&result, "paths")
}

impl Browser {
    pub(super) fn picker_preview(&self) -> Option<Value> {
        if self.detached {
            return None;
        }
        let (rows, index) = sequence(&self.rows, &self.shown, &self.selected, self.cursor?)?;
        let items: Vec<_> = rows.into_iter().map(Row::preview_item).collect();
        Some(json!({"items":items,"index":index,"source":crate::desktop_look::Source::capture(0)}))
    }

    pub(super) fn picker_file_area(
        &mut self,
        p: Palette,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        // Match sidebar_view's fixed rail. All hit-testing, scrolling and
        // keyboard navigation then use the same measured number of columns.
        self.pane_width = (f32::from(w.viewport_size().width) - 166.).max(1.);
        let area = div()
            .id("picker-files")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .relative()
            .flex()
            .when(self.multiple_files(), |d| {
                d.capture_any_mouse_down(cx.listener(|s, e, w, cx| s.marquee_begin(e, w, cx)))
            })
            .child(self.list_view(p, w, cx))
            .when_some(self.marquee_layer(p, cx), |d, layer| d.child(layer));
        if self.session.mode != Mode::File {
            return area;
        }
        area.drag_over::<ExternalPaths>(move |d, _, _, _| d.border_2().border_color(p.active))
            .on_drop(cx.listener(|s, paths: &ExternalPaths, w, cx| {
                cx.stop_propagation();
                if s.saving
                    || s.creating
                    || s.overwrite.is_some()
                    || s.address.checking()
                    || drag_out::self_drop(w)
                {
                    return;
                }
                if paths.paths().is_empty() || paths.paths().len() > 20_000 {
                    s.error = invalid();
                    cx.notify();
                    return;
                }
                if !s.multiple_files() && paths.paths().len() != 1 {
                    s.error = t("请选择一个项目。", "Select exactly one item.").to_owned();
                    cx.notify();
                    return;
                }
                s.check_drop(paths.paths().to_vec(), w, cx);
            }))
    }

    fn check_drop(&mut self, paths: Vec<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.session.picker.clone() else {
            return;
        };
        let roots = self.session.roots.clone();
        let generation = self.generation;
        let selection = self.published_selection.revision;
        self.saving = true;
        self.error.clear();
        cx.notify();
        let (tx, rx) = async_channel::bounded(1);
        let timeout = tx.clone();
        let deadline = cx.background_executor().timer(Duration::from_secs(8));
        let guard = cx.background_executor().spawn(async move {
            deadline.await;
            let _ = timeout.try_send(Err(t(
                "操作超时，请重试。",
                "The operation timed out. Please try again.",
            )
            .to_owned()));
        });
        let probe = cx.background_executor().spawn(async move {
            let _ = tx.try_send(validate_drop(paths, &picker, &roots));
        });
        cx.spawn_in(w, async move |this, cx| {
            let reply = rx.recv().await;
            drop((guard, probe));
            let _ = this.update_in(cx, |s, w, cx| {
                s.saving = false;
                cx.notify();
                // A late reply must not overwrite edited text, a new selection
                // or a visit to another directory while the disk was busy.
                if generation != s.generation
                    || selection != s.published_selection.revision
                    || s.creating
                    || s.address.checking()
                {
                    return;
                }
                match reply {
                    Ok(Ok(paths)) => s.pick_dropped_paths(paths, w, cx),
                    Ok(Err(e)) => s.error = e,
                    Err(_) => s.error = invalid(),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_SEQUENCE, Row, sequence, validate_drop};
    use crate::picker;
    use std::collections::BTreeSet;

    fn row(name: &str) -> Row {
        let mut item = Row::folder(format!(r"C:\Samples\{name}"));
        item.dir = false;
        item
    }

    #[test]
    fn space_follows_the_current_media_order_and_active_subset() {
        let mut rows = vec![
            row("a.jpg"),
            row("b.MP4"),
            row("data.zip"),
            row("sub.png"),
            row("c.png"),
        ];
        rows[3].dir = true;
        let order = [4, 2, 3, 1, 0];
        let (items, at) = sequence(&rows, &order, &BTreeSet::new(), 3).unwrap();
        assert_eq!(at, 1);
        assert_eq!(
            items.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["c.png", "b.MP4", "a.jpg"]
        );
        let (items, at) = sequence(&rows, &order, &BTreeSet::from([1, 0]), 3).unwrap();
        assert_eq!(at, 0);
        assert_eq!(items, [&rows[1], &rows[0]]);
        let (items, at) = sequence(&rows, &order, &BTreeSet::new(), 1).unwrap();
        assert_eq!(at, 0);
        assert_eq!(items, [&rows[2]]);
    }

    #[test]
    fn large_media_sequences_keep_the_cursor_at_both_edges() {
        let rows = (0..10_000)
            .map(|i| row(&format!("{i}.png")))
            .collect::<Vec<_>>();
        let order = (0..rows.len()).collect::<Vec<_>>();
        for pos in [0, 1, 6800, 9998, 9999] {
            let (items, at) = sequence(&rows, &order, &BTreeSet::new(), pos).unwrap();
            assert_eq!(items.len(), MAX_SEQUENCE);
            assert_eq!(items[at], &rows[pos]);
        }
    }

    #[test]
    fn external_drops_accept_only_complete_valid_batches_and_never_move_sources() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("sub");
        std::fs::create_dir(&folder).unwrap();
        let a = dir.path().join("文件 A.png");
        let b = folder.join("B.mp4");
        let c = dir.path().join("blocked.exe");
        for f in [&a, &b, &c] {
            std::fs::write(f, b"sample").unwrap();
        }
        let roots = [dir.path().to_str().unwrap().to_owned()];
        let mut args = vec![
            "--pick-file".to_owned(),
            "--filter".to_owned(),
            "*.png;*.mp4".to_owned(),
        ];
        let p = picker::parse(&args).unwrap().unwrap();
        assert!(validate_drop(vec![a.clone(), b.clone()], &p, &roots).is_err());
        args.push("--multiple".to_owned());
        let p = picker::parse(&args).unwrap().unwrap();
        let paths = validate_drop(vec![a.clone(), b.clone(), a.clone()], &p, &roots).unwrap();
        assert_eq!(paths, [a.to_str().unwrap(), b.to_str().unwrap()]);
        for bad in [
            c,
            folder.clone(),
            dir.path().join("missing.png"),
            dir.path().join("sub").join("..").join("文件 A.png"),
        ] {
            assert!(validate_drop(vec![a.clone(), bad], &p, &roots).is_err());
        }
        assert!(
            validate_drop(vec![a.clone()], &p, &[folder.to_str().unwrap().to_owned()]).is_err()
        );
        for f in [&a, &b] {
            assert_eq!(std::fs::read(f).unwrap(), b"sample");
        }
    }
}
