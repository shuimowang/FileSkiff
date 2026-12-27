//! Keep UI notifications cheap: no serialization on paint-only changes.
//! In particular, do not allocate a full selection per open pane before
//! finding out which sets can be published in the 1 MiB memory section.
use super::{Browser, Workspace, browser_view, side_name, tab_key, tab_pane, tab_right};
use crate::window_context::LIMIT;
use gpui::{App, EntityId};
use serde_json::{Value, json};
use std::{io, path::Path};

#[derive(PartialEq)]
struct PaneKey {
    entity: EntityId,
    view: &'static str,
    generation: u64,
    revision: u64,
    count: usize,
    loading: bool,
    navigating: bool,
    deferred: bool,
    error: bool,
}
impl PaneKey {
    fn new(b: &Browser, id: EntityId) -> Self {
        Self {
            entity: id,
            view: browser_view(b),
            generation: b.generation,
            revision: b.published_selection.revision,
            count: b.selected.len(),
            loading: b.busy,
            navigating: b.address.checking(),
            deferred: b.deferred,
            error: !b.error.is_empty(),
        }
    }
}
#[derive(PartialEq)]
struct TabKey {
    id: usize,
    right_active: bool,
    left: PaneKey,
    right: Option<PaneKey>,
}
#[derive(PartialEq)]
pub(super) struct Key {
    locale: &'static str,
    active: usize,
    tabs: Vec<TabKey>,
    shelf: Option<PaneKey>,
}
impl Key {
    pub(super) fn capture(workspace: &Workspace, cx: &App) -> Self {
        let pane = |p: &super::Pane| PaneKey::new(p.view.read(cx), p.view.entity_id());
        Self {
            locale: crate::i18n::tag(),
            active: workspace.active,
            tabs: workspace
                .tabs
                .iter()
                .map(|tab| TabKey {
                    id: tab.id,
                    right_active: tab_right(tab),
                    left: pane(&tab.left),
                    right: tab_pane(tab, true).map(pane),
                })
                .collect(),
            shelf: workspace
                .shelf
                .as_ref()
                .filter(|_| workspace.shelf_focus)
                .map(pane),
        }
    }
}

// Count the serializer's actual bytes, including escaping for backslashes
// and quotes. The array delimiters are already included in the metadata.
#[derive(Default)]
struct Size(usize);
impl io::Write for Size {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len());
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn selection_bytes<'a>(paths: impl Iterator<Item = &'a str>, count: usize) -> usize {
    if count > LIMIT / 3 {
        return usize::MAX;
    }
    let mut size = Size(count.saturating_sub(1));
    let mut seen = 0;
    for path in paths {
        if size.0.saturating_add(path.len()) > LIMIT
            || serde_json::to_writer(&mut size, path).is_err()
            || size.0 > LIMIT
        {
            return usize::MAX;
        }
        seen += 1;
    }
    if seen == count { size.0 } else { usize::MAX }
}
fn paths(b: &Browser) -> impl Iterator<Item = &str> {
    b.selected
        .iter()
        .filter_map(|id| b.rows.get(*id).map(|row| row.path.as_str()))
}

fn header(b: &Browser, own_list: bool) -> Value {
    let view = browser_view(b);
    let direct = matches!(view, "directory" | "search");
    let ready = (direct || matches!(view, "recent" | "shelf"))
        && !b.deferred
        && !b.busy
        && !b.address.checking()
        && b.error.is_empty();
    let mut result = json!({"path":direct.then_some(&b.session.path),"ready":ready,"view":view,
        "selectionCount":if view=="recycleBin"{0}else{b.selected.len()},"truncated":false});
    if b.address.checking() {
        result["navigating"] = true.into();
    }
    if b.deferred {
        result["deferred"] = true.into();
    }
    if own_list {
        result["selection"] = Value::Array(vec![]);
    }
    result
}

struct Group<'a> {
    at: Option<(usize, &'static str)>,
    bytes: usize,
    browser: &'a Browser,
}
impl<'a> Group<'a> {
    fn add(groups: &mut Vec<Self>, browser: &'a Browser, at: Option<(usize, &'static str)>) {
        if browser.selected.is_empty() || browser.source == "bin" {
            return;
        }
        let cost = &browser.published_selection.cost;
        let bytes = cost.get().unwrap_or_else(|| {
            let bytes = selection_bytes(paths(browser), browser.selected.len());
            cost.set(Some(bytes));
            bytes
        });
        groups.push(Self { at, bytes, browser });
    }
}
fn header_room(data: &Value) -> usize {
    let mut size = Size::default();
    if serde_json::to_writer(&mut size, data).is_err() {
        return 0;
    }
    LIMIT.saturating_sub(size.0)
}
fn publish_group(
    target: &mut Value,
    room: &mut usize,
    bytes: usize,
    selection: impl FnOnce() -> Vec<Value>,
) {
    if bytes > *room {
        target["truncated"] = true.into();
        return;
    }
    *room -= bytes;
    target["selection"] = Value::Array(selection());
}
pub(super) fn build(workspace: &Workspace, cx: &App) -> Value {
    let current = workspace.current();
    let mut snapshot = header(current.read(cx), true);
    let active = workspace.active;
    let side = side_name(tab_right(workspace.tab()));
    snapshot["schema"] = 2.into();
    snapshot["activeTab"] = active.into();
    snapshot["activeTabId"] = tab_key(workspace.tab().id).into();
    snapshot["activePane"] = side.into();
    let mut groups = vec![];
    Group::add(&mut groups, current.read(cx), None);
    let mut tabs = Vec::with_capacity(workspace.tabs.len());
    for (i, t) in workspace.tabs.iter().enumerate() {
        let right = tab_right(t);
        let mut pane_data = |p: &super::Pane, name| {
            let own = p.view.entity_id() != current.entity_id();
            let b = p.view.read(cx);
            if own {
                Group::add(&mut groups, b, Some((i, name)))
            }
            header(b, own)
        };
        let left_data = pane_data(&t.left, "left");
        let right_data = tab_pane(t, true)
            .map(|p| pane_data(p, "right"))
            .unwrap_or_default();
        let pane = if right { &right_data } else { &left_data };
        let view = t.current().view.read(cx);
        let path = Path::new(&view.session.path);
        let title = view
            .virtual_location()
            .map(|(name, _)| name)
            .or_else(|| path.file_name().and_then(|x| x.to_str()))
            .unwrap_or(&view.session.path);
        tabs.push(json!({"id":tab_key(t.id),"active":i==active,"title":title,"path":pane["path"],
            "activePane":side_name(right),"view":pane["view"],"left":left_data["path"],"right":right_data["path"],
            "split":t.split,"panes":{"left":left_data,"right":right_data}}));
    }
    snapshot["tabs"] = Value::Array(tabs);
    if groups.is_empty() {
        return snapshot;
    }
    let mut room = header_room(&snapshot);
    // Keep the active group first, then the largest number of complete
    // secondary selections. Never supply a partial set as a complete one.
    groups.sort_by_key(|g| (g.at.is_some(), g.bytes));
    for g in groups {
        let target = if let Some((i, side)) = g.at {
            &mut snapshot["tabs"][i]["panes"][side]
        } else {
            &mut snapshot
        };
        publish_group(target, &mut room, g.bytes, || {
            paths(g.browser)
                .map(|p| Value::String(p.to_owned()))
                .collect()
        });
    }
    if !workspace.shelf_focus && snapshot["truncated"] == true {
        snapshot["tabs"][active]["panes"][side]["truncated"] = true.into();
    }
    snapshot
}

#[cfg(test)]
mod tests {
    use super::{LIMIT, header_room, publish_group, selection_bytes};
    use serde_json::{Value, json};

    fn group(n: usize) -> Value {
        json!({"selection":[],"selectionCount":n,"truncated":false})
    }
    #[test]
    fn published_snapshot_keeps_live_selection_before_background_tabs() {
        let mut state = group(1);
        state["tabs"] = json!([{"panes":{"right":group(1)}}]);
        let mut room = header_room(&state);
        let path = r"C:\资料\🧭.txt";
        publish_group(
            &mut state,
            &mut room,
            selection_bytes([path].into_iter(), 1),
            || vec![path.into()],
        );
        publish_group(
            &mut state["tabs"][0]["panes"]["right"],
            &mut room,
            LIMIT,
            || panic!("oversized group allocated"),
        );
        assert_eq!(state["selection"], json!([path]));
        assert_eq!(state["truncated"], false);
        assert_eq!(state["tabs"][0]["panes"]["right"]["truncated"], true);
        assert_eq!(state["tabs"][0]["panes"]["right"]["selectionCount"], 1);
        assert!(serde_json::to_vec(&state).unwrap().len() <= LIMIT);
    }

    #[test]
    fn oversized_or_missing_rows_leave_space_for_smaller_groups() {
        let mut room = 80;
        let mut large = group(20_000);
        publish_group(&mut large, &mut room, usize::MAX, || {
            panic!("must not materialize paths")
        });
        assert_eq!(large["truncated"], true);
        assert_eq!(large["selectionCount"], 20_000);
        assert_eq!(large["selection"], json!([]));
        assert_eq!(room, 80);
        assert_eq!(selection_bytes(["one"].into_iter(), 2), usize::MAX);
        let mut small = group(1);
        publish_group(&mut small, &mut room, 80, || vec!["test".into()]);
        assert_eq!(small["truncated"], false);
        assert_eq!(room, 0);
    }

    #[test]
    fn budget_is_exact_for_backslashes_utf8_and_json_escape_sequences() {
        let items = [
            r"C:\目录\🦋",
            "tab\t\"quote\"",
            "中文\nescape\\end",
            "\u{0003}",
        ];
        let size = selection_bytes(items.into_iter(), items.len());
        assert_eq!(size + 2, serde_json::to_vec(&items).unwrap().len());
        let mut state = group(items.len());
        let mut room = header_room(&state);
        publish_group(&mut state, &mut room, size, || {
            items.map(Value::from).to_vec()
        });
        assert_eq!(room + serde_json::to_vec(&state).unwrap().len(), LIMIT);
        let escaped = "\\".repeat(LIMIT / 2);
        assert_eq!(
            selection_bytes([escaped.as_str()].into_iter(), 1),
            usize::MAX
        );
    }
}
