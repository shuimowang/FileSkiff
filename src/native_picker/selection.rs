//! Restore list navigation by path. Row numbers belong to one view of a
//! directory and are no longer meaningful after sorting, filtering or reload.
use super::{Browser, Row};
use gpui::{App, Pixels, Point};
use std::path::{Path, PathBuf};

// Captures which selection version the local command publisher has seen.
// Track actual edits instead of hashing every selected path on every repaint.
#[derive(Default)]
pub(super) struct PublishedSelection {
    pub(super) revision: u64,
    pub(super) cost: std::cell::Cell<Option<usize>>,
}
impl PublishedSelection {
    pub(super) fn changed(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.cost.set(None);
    }
}

pub(super) fn result_parent(path: &str, folder: bool) -> Option<PathBuf> {
    let path = Path::new(path);
    let dir = if folder { path } else { path.parent()? };
    dir.is_absolute().then(|| dir.to_owned())
}

#[derive(Default, Clone)]
pub(super) struct Position {
    pub(super) offset: Point<Pixels>,
    cursor: Option<String>,
    anchor: Option<String>,
    focus: Option<String>,
}

pub(super) fn remap(
    aliases: &std::collections::HashMap<String, String>,
    selected: &mut [String],
    position: Option<&mut Position>,
) {
    if aliases.is_empty() {
        return;
    }
    let apply = |name: &mut String| {
        if let Some(actual) = aliases.get(name) {
            name.clone_from(actual);
        }
    };
    selected.iter_mut().for_each(apply);
    if let Some(p) = position {
        for name in [&mut p.cursor, &mut p.anchor, &mut p.focus]
            .into_iter()
            .flatten()
        {
            apply(name);
        }
    }
}

pub(super) fn matches<'a>(
    requested: &'a [String],
    shown: &'a [usize],
    rows: &'a [Row],
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let mut remaining: std::collections::HashSet<&str> =
        requested.iter().map(String::as_str).collect();
    shown.iter().enumerate().filter_map(move |(pos, &id)| {
        remaining
            .remove(rows[id].path.as_str())
            .then_some((pos, id))
    })
}

fn resolve<'a>(name: Option<&str>, names: impl Iterator<Item = &'a str>) -> Option<usize> {
    let name = name?;
    names
        .enumerate()
        .find_map(|(i, key)| (key == name).then_some(i))
}

// A disappearing row has no selection and no actionable keyboard focus.
// Remember only its neighbours for the next unmodified Up or Down.
pub(super) struct Neighbours {
    up: Option<String>,
    down: Option<String>,
}
impl Neighbours {
    pub(super) fn capture(list: &Browser) -> Option<Self> {
        if list.session.mode != super::Mode::Browse
            || !list.source.is_empty()
            || list.tile_edge != 0
            || list.selected.len() != 1
            || list.focus_only.is_some()
        {
            return None;
        }
        let pos = list.cursor?;
        if !list.selected.contains(list.shown.get(pos)?) {
            return None;
        }
        let path = |i: usize| list.shown.get(i).map(|&id| list.rows[id].path.clone());
        Some(Self {
            up: pos.checked_sub(1).and_then(path),
            down: path(pos + 1),
        })
    }
    pub(super) fn find(&self, up: bool, shown: &[usize], rows: &[Row]) -> Option<usize> {
        let lookup = |name: &Option<String>| {
            resolve(
                name.as_deref(),
                shown.iter().map(|&i| rows[i].path.as_str()),
            )
        };
        let (first, second) = if up {
            (&self.up, &self.down)
        } else {
            (&self.down, &self.up)
        };
        lookup(first).or_else(|| lookup(second))
    }
}

impl Position {
    pub(super) fn capture(list: &Browser) -> Self {
        let path = |slot: Option<usize>| {
            slot.and_then(|slot| list.shown.get(slot))
                .and_then(|id| list.rows.get(*id))
                .map(|row| row.path.clone())
        };
        Self {
            offset: list.scroll.0.borrow().base_handle.offset(),
            cursor: path(list.cursor),
            anchor: path(list.anchor),
            focus: path(list.focus_only),
        }
    }
    pub(super) fn apply(&self, list: &mut Browser) {
        let find = |wanted: &Option<String>| {
            resolve(
                wanted.as_deref(),
                list.shown.iter().map(|i| list.rows[*i].path.as_str()),
            )
        };
        if list.selected.len() > 1
            && let Some(cursor) = find(&self.cursor)
            && list.selected.contains(&list.shown[cursor])
        {
            list.cursor = Some(cursor);
        }
        // A Ctrl-toggle can leave the range anchor outside the selection.
        // The keyboard-only focus ring can exist without any selection at all.
        list.anchor = if self.anchor == self.cursor && list.cursor.is_some() {
            list.cursor
        } else {
            find(&self.anchor).or(list.cursor)
        };
        list.focus_only = find(&self.focus);
    }
}

#[derive(Default)]
pub(super) struct Pending {
    ignored_through: usize,
    paths: Vec<String>,
    in_read: bool,
}
impl Pending {
    pub(super) fn clear(&mut self) {
        self.paths.clear();
        self.in_read = false;
    }
    fn user_chose(&mut self, last_job: usize) {
        self.ignored_through = last_job;
        self.clear();
    }
    pub(super) fn offer(&mut self, job: Option<usize>, paths: Vec<String>) {
        if !paths.is_empty() && job.is_none_or(|id| id > self.ignored_through) {
            self.paths = paths;
            self.in_read = false;
        }
    }
    pub(super) fn begin(&mut self) {
        self.in_read = true;
    }
    // An enumeration started before the operation finished can lack its
    // output. Leave the reveal for the already scheduled dirty refresh.
    pub(super) fn finish(&mut self) -> Vec<String> {
        if std::mem::take(&mut self.in_read) {
            std::mem::take(&mut self.paths)
        } else {
            Vec::new()
        }
    }
}

// Update the selected rows once, by exact source path, after a successful
// commit. No retained aliases: a later file reusing an old name is unrelated.
// Keep the existing row IDs and scroll anchor until the index sorts the page.
fn remap_renamed_rows<'a>(
    rows: &mut [Row],
    selected: &std::collections::BTreeSet<usize>,
    changes: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> bool {
    let mapping: std::collections::HashMap<_, _> = changes.into_iter().collect();
    let mut changed = false;
    for &index in selected {
        if let Some(row) = rows.get_mut(index)
            && let Some(&path) = mapping.get(row.path.as_str())
        {
            row.name = super::data::label(path).to_owned();
            row.path = path.to_owned();
            changed = true;
        }
    }
    changed
}

impl Browser {
    pub(super) fn committed_search_renames<'a>(
        &mut self,
        changes: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) {
        if self.source == "search" && remap_renamed_rows(&mut self.rows, &self.selected, changes) {
            self.published_selection.changed();
        }
    }

    // Sorting and removing a filter only change the displayed order. Keep
    // stable row IDs here, without allocating or matching any paths.
    pub(super) fn keep_row_positions(&mut self, reorder: impl FnOnce(&mut Self)) {
        let id = |pos: Option<usize>| pos.and_then(|n| self.shown.get(n)).copied();
        let (cursor, anchor, focus) = (id(self.cursor), id(self.anchor), id(self.focus_only));
        reorder(self);
        if self.busy {
            return;
        }
        let locate = |row| self.shown.iter().position(|idx| *idx == row);
        self.cursor = cursor.and_then(locate);
        self.anchor = if anchor == cursor {
            self.cursor
        } else {
            anchor.and_then(locate)
        };
        self.focus_only = focus.and_then(locate);
    }

    pub(super) fn user_selection(&mut self, cx: &App) {
        self.neighbours = None;
        let last_job = self
            .ops
            .center
            .as_ref()
            .map_or(0, |center| center.read(cx).latest_job());
        self.next_selection.user_chose(last_job);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn confirmed_search_renames_respect_swaps_folders_and_later_row_choices() {
        let names = [
            r"C:\A\x.txt",
            r"C:\A\y.txt",
            r"D:\B\x.txt",
            r"C:\A\X.txt",
            r"C:\A\z.txt",
        ];
        let mut rows = names.map(|p| Row::folder(p.to_owned()));
        let selected = [0, 1, 2, 3].into_iter().collect();
        assert!(remap_renamed_rows(
            &mut rows,
            &selected,
            [
                (names[0], names[1]),
                (names[1], names[0]),
                (names[2], r"D:\B\X.txt"),
                (names[4], r"C:\A\changed.txt")
            ]
        ));
        assert_eq!(rows[0].name, "y.txt");
        assert_eq!(rows[1].path, names[0]);
        assert_eq!(rows[2].path, r"D:\B\X.txt");
        assert_eq!(rows[3].path, names[3]);
        assert_eq!(rows[4].path, names[4]);
    }

    #[test]
    fn exact_match_has_no_selection_threshold_and_consumes_each_request_once() {
        let first = "İ.txt".to_owned();
        let different = "i\u{0307}.txt".to_owned();
        assert_eq!(first.to_lowercase(), different.to_lowercase());
        let mut rows = vec![
            Row::folder(different.clone()),
            Row::folder(first.clone()),
            Row::folder(first.clone()),
        ];
        rows.extend((1..20000).map(|n| Row::folder(format!("item-{n}"))));
        let shown: Vec<_> = (0..rows.len()).collect();
        for len in [1, 8, 9, 20000] {
            let mut names = vec![first.clone()];
            names.extend((1..len).map(|n| format!("item-{n}")));
            let selected: Vec<_> = matches(&names, &shown, &rows)
                .map(|(_, i)| rows[i].path.clone())
                .collect();
            assert_eq!(selected, names);
        }
        assert_eq!(matches(&[first, different], &shown, &rows).count(), 2);
    }
    #[test]
    fn editing_a_result_uses_its_folder_even_for_a_network_share() {
        let path = Path::new(r"C:\资料");
        assert_eq!(
            result_parent(r"C:\资料\草稿.txt", false).as_deref(),
            Some(path)
        );
        assert_eq!(result_parent(r"C:\资料", true).as_deref(), Some(path));
        assert_eq!(
            result_parent(r"\\server\share\item.txt", false).as_deref(),
            Some(Path::new(r"\\server\share\"))
        );
        assert_eq!(result_parent("label", false), None);
    }
    #[test]
    fn cursor_and_keyboard_can_follow_items_independently() {
        let rows = || ["00", "A", "C", "D", "E"].into_iter();
        assert_eq!(resolve(Some("d"), rows()), None);
        assert_eq!(resolve(Some("D"), rows()), Some(3));
        assert_eq!(resolve(Some("A"), rows()), Some(1));
        assert_eq!(resolve(Some("B"), rows()), None);
        assert_eq!(resolve(None, rows()), None);
    }
    #[test]
    fn missing_row_resumes_from_neighbours_without_selecting_the_next_delete_target() {
        let rows = ["A", "B", "D", "E"].map(|s| Row::folder(s.to_owned()));
        let n = Neighbours {
            up: Some("B".into()),
            down: Some("D".into()),
        };
        assert_eq!(n.find(true, &[0, 1, 2, 3], &rows), Some(1));
        assert_eq!(n.find(false, &[0, 1, 2, 3], &rows), Some(2));
        assert_eq!(n.find(false, &[0, 1], &rows), Some(1));
        assert_eq!(n.find(false, &[], &rows), None);
    }
    #[test]
    fn transfers_respect_later_selection_but_can_select_new_work() {
        let mut waiting = Pending::default();
        waiting.offer(Some(1), vec!["old".into()]);
        waiting.begin();
        waiting.user_chose(2);
        waiting.offer(Some(2), vec!["previous".into()]);
        assert!(waiting.finish().is_empty());
        waiting.begin();
        assert!(waiting.finish().is_empty());
        waiting.offer(Some(3), vec!["fresh".into()]);
        waiting.begin();
        assert_eq!(waiting.finish(), ["fresh"]);
        waiting.offer(None, vec!["rename".into()]);
        waiting.begin();
        assert_eq!(waiting.finish(), ["rename"]);
    }
    #[test]
    fn stale_read_does_not_consume_a_later_reveal() {
        let mut waiting = Pending::default();
        waiting.begin();
        waiting.offer(Some(1), vec!["new".into()]);
        assert!(waiting.finish().is_empty());
        waiting.begin();
        assert_eq!(waiting.finish(), ["new"]);
        waiting.begin();
        assert!(waiting.finish().is_empty());
    }
}
