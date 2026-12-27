//! Restore list navigation by path. Row numbers belong to one view of a
//! directory and are no longer meaningful after sorting, filtering or reload.
use super::Browser;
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

fn resolve<'a>(name: Option<&str>, names: impl Iterator<Item = &'a str>) -> Option<usize> {
    let name = name?;
    names
        .enumerate()
        .find_map(|(i, key)| key.eq_ignore_ascii_case(name).then_some(i))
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

impl Browser {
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
        assert_eq!(resolve(Some("d"), rows()), Some(3));
        assert_eq!(resolve(Some("A"), rows()), Some(1));
        assert_eq!(resolve(Some("B"), rows()), None);
        assert_eq!(resolve(None, rows()), None);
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
