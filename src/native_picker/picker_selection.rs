//! The modal picker can retain a selection that no longer fits on screen.
//! Visible row indices still drive focus, preview, range selection and copy.
//! Only explicitly selected files are retained across name filters or pages.
use super::{Browser, Row};
use crate::i18n::t;
use gpui::{App, Context, ScrollStrategy, Window};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

type ShelfTicket = Option<(u64, u64)>;

#[derive(Default)]
pub(super) struct Hidden(BTreeMap<String, ShelfTicket>);

impl Hidden {
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn remember(&mut self, rows: &[Row], selected: &BTreeSet<usize>) {
        for &index in selected {
            if let Some(row) = rows.get(index).filter(|row| !row.dir) {
                self.0.insert(row.path.clone(), row.shelf);
            }
        }
    }

    // Exact paths distinguish same-named results and case-sensitive folders.
    // A new shelf revision must not silently replace the original ticket.
    fn restore(&mut self, rows: &[Row], shown: &[usize], selected: &mut BTreeSet<usize>) {
        for &index in shown {
            if self.is_empty() {
                break;
            }
            let row = &rows[index];
            if !row.dir && self.0.get(&row.path) == Some(&row.shelf) {
                self.0.remove(&row.path);
                selected.insert(index);
            }
        }
    }
}

impl Browser {
    pub(super) fn picker_hidden_count(&self) -> usize {
        self.picker_hidden.0.len()
    }

    pub(super) fn picker_selected_count(&self) -> usize {
        self.selected.len() + self.picker_hidden_count()
    }

    pub(super) fn picker_hidden_paths(&self) -> impl Iterator<Item = &str> {
        self.picker_hidden.0.keys().map(String::as_str)
    }

    pub(super) fn picker_first_path(&self) -> Option<&str> {
        self.at()
            .map(|row| row.path.as_str())
            .or_else(|| self.picker_items().next().map(|(path, _)| path))
    }

    pub(super) fn picker_items(&self) -> impl Iterator<Item = (&str, ShelfTicket)> {
        self.selected
            .iter()
            .map(|id| {
                let row = &self.rows[*id];
                (row.path.as_str(), row.shelf)
            })
            .chain(self.picker_hidden.0.iter().map(|(p, &s)| (p.as_str(), s)))
    }

    pub(super) fn clear_hidden_picker_selection(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.picker_hidden.is_empty() || self.saving {
            return;
        }
        self.user_selection(cx);
        self.picker_hidden.clear();
        self.error.clear();
        self.sync_picker_name(w, cx);
        cx.notify();
    }

    pub(super) fn filter_picker_files(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.multiple_files() || self.picker_selected_count() == 0 {
            self.refilter(w, cx);
            return;
        }
        self.picker_hidden.remember(&self.rows, &self.selected);
        self.selected.clear();
        self.published_selection.changed();
        self.jump.clear();
        self.keep_row_positions(|s| s.apply_filter(cx));
        self.restore_picker_files(w, cx);
        if self.filter.read(cx).value().is_empty()
            && let Some(pos) = self.focus_only.or(self.cursor)
        {
            self.scroll
                .scroll_to_item_strict(pos / self.columns(), ScrollStrategy::Nearest);
        }
    }

    pub(super) fn restore_picker_files(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.picker_hidden
            .restore(&self.rows, &self.shown, &mut self.selected);
        self.cursor = self
            .cursor
            .filter(|&pos| {
                self.shown
                    .get(pos)
                    .is_some_and(|id| self.selected.contains(id))
            })
            .or_else(|| self.shown.iter().position(|id| self.selected.contains(id)));
        self.anchor = self.anchor.or(self.cursor);
        self.sync_picker_name(w, cx);
    }

    // Opt in only for refreshing, sorting or paging an unchanged source.
    // Ordinary navigation, a new query and manual name edits reset the set.
    pub(super) fn reload_picker_page(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.multiple_files() || self.picker_selected_count() == 0 {
            self.reload(w, cx);
            return;
        }
        let mut hidden = std::mem::take(&mut self.picker_hidden);
        hidden.remember(&self.rows, &self.selected);
        // Avoid replaying a duplicate reveal after the user edits the name
        // or removes hidden items while the next page is still loading.
        self.session.reveal.clear();
        self.reload(w, cx);
        self.picker_hidden = hidden;
        self.sync_picker_name(w, cx);
    }

    pub(super) fn picker_composing(&self, cx: &App) -> bool {
        [&self.filter, &self.location, &self.name, &self.folder_input]
            .into_iter()
            .any(|field| field.read(cx).is_composing())
            || (self.source == "search" && self.search.composing(cx))
    }
}

pub(super) fn candidate<'a>(
    items: impl Iterator<Item = (&'a str, ShelfTicket)>,
    shelf: bool,
) -> Result<Value, String> {
    let mut paths = Vec::new();
    let mut ids = Vec::new();
    let mut revision = None;
    for (path, ticket) in items {
        paths.push(path);
        if shelf {
            let Some((id, rev)) = ticket.filter(|(_, rev)| revision.is_none_or(|r| r == *rev))
            else {
                return Err(t(
                    "暂存清单已变化，请刷新后重试。",
                    "The shelf changed. Refresh it and try again.",
                )
                .into());
            };
            ids.push(id);
            revision = Some(rev);
        }
    }
    let mut args = json!({"paths":paths});
    if let Some(revision) = revision {
        args["shelf"] = json!({"ids":ids,"revision":revision});
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> Row {
        let mut row = Row::folder(path.to_owned());
        row.dir = false;
        row
    }

    #[test]
    fn four_selected_survive_narrow_empty_reordered_and_cleared_views() {
        let rows = ["01", "02", "03", "04"].map(file);
        let mut selected = BTreeSet::from([0, 1, 2, 3]);
        let mut hidden = Hidden::default();
        for (shown, expected) in [(vec![0], 3), (vec![], 4), (vec![3, 2, 1, 0], 0)] {
            hidden.remember(&rows, &selected);
            selected.clear();
            hidden.restore(&rows, &shown, &mut selected);
            assert_eq!(hidden.0.len(), expected);
            assert_eq!(selected, shown.into_iter().collect());
        }
        hidden.remember(&rows, &selected);
        selected.clear();
        hidden.restore(&rows, &[1], &mut selected);
        hidden.clear();
        hidden.restore(&rows, &[0, 1, 2, 3], &mut selected);
        assert_eq!(selected, BTreeSet::from([1]));
    }

    #[test]
    fn paging_never_selects_a_folder_or_an_unrelated_row_at_the_same_index() {
        let mut hidden = Hidden::default();
        let first = [file(r"D:\a\01"), Row::folder(r"D:\a".into())];
        hidden.remember(&first, &BTreeSet::from([0, 1]));
        let mut selected = BTreeSet::new();
        hidden.restore(&[file(r"D:\b\01")], &[0], &mut selected);
        assert!(selected.is_empty());
        assert_eq!(hidden.0.len(), 1);
        hidden.restore(&first, &[1, 0], &mut selected);
        assert_eq!(selected, BTreeSet::from([0]));
        assert!(hidden.is_empty());
    }

    #[test]
    fn hidden_shelf_items_keep_their_original_ids_and_revision() {
        let mut a = file("a");
        a.shelf = Some((1, 9));
        let mut hidden = Hidden::default();
        hidden.remember(&[a.clone()], &BTreeSet::from([0]));
        a.shelf = Some((2, 10));
        let mut selected = BTreeSet::new();
        hidden.restore(&[a], &[0], &mut selected);
        assert!(selected.is_empty());
        let check = |rev| {
            candidate(
                [("b", Some((7, rev))), ("a", hidden.0["a"])].into_iter(),
                true,
            )
        };
        assert_eq!(
            check(9).unwrap(),
            json!({"paths":["b","a"], "shelf":{"ids":[7,1],"revision":9}})
        );
        assert!(check(10).is_err());
    }
}
