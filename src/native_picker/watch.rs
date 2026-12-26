//! Nonrecursive notifications for the visible GPUI panes. All native watch
//! registration and disposal happens off the UI thread (UNC paths may stall).
use super::workspace::Workspace;
use async_channel::{Receiver, Sender, bounded};
use gpui::{Context, Window};
use notify::{EventKind, RecursiveMode, Watcher};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};

type Directories = BTreeMap<String, PathBuf>;
const QUIET: Duration = Duration::from_millis(140);
const BURST_WINDOWS: usize = 4;

fn visible(paths: Vec<String>) -> Directories {
    let mut result = Directories::new();
    for path in paths {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            continue;
        }
        result.entry(crate::files::path_key(&path)).or_insert(path);
        if result.len() == 2 {
            break;
        }
    }
    result
}

const CHANGE_LIMIT: usize = 128;
#[derive(Default)]
pub(super) struct Changes {
    rescan: bool,
    names: std::collections::HashSet<String>,
}
impl Changes {
    fn record(&mut self, event: &notify::Result<notify::Event>) {
        if self.rescan {
            return;
        }
        if let Ok(e) = event
            && !e.need_rescan()
            && !e.paths.is_empty()
        {
            for path in &e.paths {
                if !path.is_absolute() || self.names.len() >= CHANGE_LIMIT {
                    self.names.clear();
                    self.rescan = true;
                    return;
                }
                self.names.insert(crate::files::path_key(path));
            }
        } else {
            self.names.clear();
            self.rescan = true;
        }
    }
    pub(super) fn affects(&self, path: &str) -> bool {
        self.rescan
            || self
                .names
                .contains(&crate::files::path_key(std::path::Path::new(path)))
    }
}

// Notification paths and wakeups have different lifetimes. A burst of
// changes in one pane must not fill a channel and lose the other pane's edit.
pub(super) type Batch = BTreeMap<String, Changes>;
type Inbox = std::sync::Arc<std::sync::Mutex<Batch>>;

fn listen(requests: Receiver<Directories>, changes: Sender<()>, inbox: Inbox) {
    let mut watches = BTreeMap::new();
    while let Ok(desired) = requests.recv_blocking() {
        if requests.is_closed() {
            break;
        }
        watches.retain(|key, _| desired.contains_key(key));
        for (key, path) in desired {
            if requests.is_closed() || !requests.is_empty() {
                break;
            }
            if watches.contains_key(&key) {
                continue;
            }
            let tx = changes.clone();
            let changed = key.clone();
            let pending = inbox.clone();
            let Ok(mut watcher) = notify::recommended_watcher(
                move |event: notify::Result<notify::Event>| {
                    if matches!(event, Ok(ref e) if matches!(e.kind, EventKind::Access(_)) && !e.need_rescan())
                    {
                        return;
                    }
                    let mut batch = pending.lock().unwrap_or_else(|e| e.into_inner());
                    // Watch replacement is asynchronous. Ignore old events.
                    let Some(info) = batch.get_mut(&changed) else {
                        return;
                    };
                    info.record(&event);
                    drop(batch);
                    let _ = tx.try_send(());
                },
            ) else {
                continue;
            };
            if watcher.watch(&path, RecursiveMode::NonRecursive).is_ok() {
                watches.insert(key, watcher);
            }
        }
    }
}

fn set_visible(inbox: &Inbox, desired: &Directories) {
    let mut batch = inbox.lock().unwrap_or_else(|e| e.into_inner());
    batch.retain(|key, _| desired.contains_key(key));
    for key in desired.keys() {
        batch.entry(key.clone()).or_default();
    }
}
fn take_changes(inbox: &Inbox) -> Batch {
    inbox
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter_mut()
        .filter(|(_, item)| item.rescan || !item.names.is_empty())
        .map(|(key, item)| (key.clone(), std::mem::take(item)))
        .collect()
}

pub(super) struct DirectoryWatch {
    requests: Sender<Directories>,
    changes: Receiver<()>,
    visible: Directories,
    inbox: Inbox,
}

impl DirectoryWatch {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Workspace>) -> Self {
        Self::for_view(w, cx, Workspace::watch_refresh)
    }
    pub(super) fn for_view<V: 'static>(
        w: &mut Window,
        cx: &mut Context<V>,
        refresh: fn(&mut V, &Batch, &mut Window, &mut Context<V>),
    ) -> Self {
        let (requests, updates) = bounded(1);
        let (output, changes) = bounded(1);
        let inbox = Inbox::default();
        let producer = inbox.clone();
        let _ = std::thread::Builder::new()
            .name("fileskiff-gpui-watch".into())
            .spawn(move || listen(updates, output, producer));
        let pending = inbox.clone();
        let events = changes.clone();
        cx.spawn_in(w, async move |this, cx| {
            while events.recv().await.is_ok() {
                // Sleep only on changes; keep making progress during a copy.
                for _ in 0..BURST_WINDOWS {
                    cx.background_executor().timer(QUIET).await;
                    if events.is_closed() {
                        return;
                    }
                    if events.try_recv().is_err() {
                        break;
                    }
                }
                let dirty = take_changes(&pending);
                if !dirty.is_empty()
                    && this
                        .update_in(cx, |s, w, cx| refresh(s, &dirty, w, cx))
                        .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            requests,
            changes,
            visible: Directories::new(),
            inbox,
        }
    }

    pub(super) fn set(&mut self, paths: Vec<String>) {
        let desired = visible(paths);
        if self.visible.keys().eq(desired.keys()) {
            return;
        }
        set_visible(&self.inbox, &desired);
        self.visible = desired.clone();
        let _ = self.requests.force_send(desired);
    }
}

impl super::Browser {
    pub(super) fn picker_changes(
        &mut self,
        changes: &Batch,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.source.is_empty() {
            return;
        }
        let key = crate::files::path_key(std::path::Path::new(&self.session.path));
        if let Some(group) = changes.get(&key) {
            self.invalidate_content(Some(group), cx);
            self.refresh_preserving(w, cx);
        }
    }

    pub(super) fn invalidate_content(&mut self, changed: Option<&Changes>, cx: &mut Context<Self>) {
        let directory = crate::files::path_key(std::path::Path::new(&self.session.path));
        let affects = |path: &str| {
            if let Some(changes) = changed
                && !changes.affects(path)
            {
                return false;
            }
            changed.is_none() && !self.source.is_empty()
                || std::path::Path::new(path)
                    .parent()
                    .is_some_and(|p| crate::files::path_key(p) == directory)
        };
        crate::previews::invalidate_icons(&affects, changed.is_none());
        self.icons.invalidate(&affects, changed.is_none());
        self.tiles.invalidate(affects, cx);
        if self.selected.len() == 1
            && let Some(item) = self.at()
            && changed.is_none_or(|c| c.affects(&item.path))
        {
            cx.emit(super::PaneEvent::RefreshPreview(item.path.clone()));
        }
    }
}

impl Drop for DirectoryWatch {
    fn drop(&mut self) {
        self.changes.close();
        self.requests.close();
        // No join here. The background listener drops its watchers on exit.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_in_one_pane_cannot_displace_another_or_follow_navigation() {
        let batch = Inbox::default();
        set_visible(&batch, &visible(vec![r"D:\A".into(), r"D:\B".into()]));
        {
            let mut locked = batch.lock().unwrap();
            for n in 0..=CHANGE_LIMIT {
                locked
                    .get_mut(r"d:\a")
                    .unwrap()
                    .record(&Ok(notify::Event::new(EventKind::Any)
                        .add_path(PathBuf::from(format!(r"D:\A\{n}")))));
            }
            locked.get_mut(r"d:\b").unwrap().record(&Ok(
                notify::Event::new(EventKind::Any).add_path(PathBuf::from(r"D:\B\report.txt"))
            ));
        }
        let changed = take_changes(&batch);
        assert_eq!(changed.len(), 2);
        assert!(changed[r"d:\a"].rescan);
        assert!(changed[r"d:\a"].names.is_empty());
        assert!(changed[r"d:\b"].affects(r"d:\B\REPORT.txt"));
        assert!(!changed[r"d:\b"].affects(r"d:\B\other.txt"));
        assert!(take_changes(&batch).is_empty());
        batch
            .lock()
            .unwrap()
            .get_mut(r"d:\a")
            .unwrap()
            .record(&Err(notify::Error::generic("overflow")));
        set_visible(&batch, &visible(vec![r"D:\B".into()]));
        assert!(take_changes(&batch).is_empty());
    }
    #[test]
    fn duplicate_paths_and_pane_order_do_not_change_watches() {
        let a = visible(vec![r"C:\one".into(), r"C:\two".into()]);
        let b = visible(vec![
            r"C:\TWO\".into(),
            r"C:/one".into(),
            r"C:\three".into(),
        ]);
        assert!(a.keys().eq(b.keys()));
        assert_eq!(b.len(), 2);
        assert!(visible(vec![String::new(), "recent".into()]).is_empty());
    }

    #[test]
    fn pending_navigation_keeps_only_latest_pair() {
        let (tx, rx) = bounded(1);
        for n in 0..500 {
            tx.force_send(visible(vec![format!(r"C:\{n}")])).unwrap();
        }
        assert_eq!(rx.len(), 1);
        assert_eq!(rx.try_recv().unwrap(), visible(vec![r"C:\499".into()]));
    }
}
