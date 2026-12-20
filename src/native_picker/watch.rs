//! Nonrecursive notifications for the visible GPUI panes. All native watch
//! registration and disposal happens off the UI thread (UNC paths may stall).
use super::workspace::Workspace;
use async_channel::{Receiver, Sender, bounded};
use gpui::{Context, Window};
use notify::{EventKind, RecursiveMode, Watcher};
use std::{cell::RefCell, collections::BTreeMap, path::PathBuf, rc::Rc, time::Duration};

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

fn listen(requests: Receiver<Directories>, changes: Sender<String>) {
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
            let Ok(mut watcher) = notify::recommended_watcher(
                move |event: notify::Result<notify::Event>| {
                    if matches!(event, Ok(ref e) if matches!(e.kind, EventKind::Access(_)) && !e.need_rescan())
                    {
                        return;
                    }
                    // An overflow means "re-enumerate", just like a file change.
                    let _ = tx.try_send(changed.clone());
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

pub(super) struct DirectoryWatch {
    requests: Sender<Directories>,
    changes: Receiver<String>,
    visible: Rc<RefCell<Directories>>,
}

impl DirectoryWatch {
    pub(super) fn new(w: &mut Window, cx: &mut Context<Workspace>) -> Self {
        Self::for_view(w, cx, Workspace::watch_refresh)
    }
    pub(super) fn for_view<V: 'static>(
        w: &mut Window,
        cx: &mut Context<V>,
        refresh: fn(&mut V, &mut Window, &mut Context<V>),
    ) -> Self {
        // Only the latest pair of panes is needed, even when jumping rapidly
        // between tabs while a previous watch is still being established.
        let (requests, updates) = bounded(1);
        let (output, changes) = bounded(2);
        let _ = std::thread::Builder::new()
            .name("fileskiff-gpui-watch".into())
            .spawn(move || listen(updates, output));

        let visible = Rc::new(RefCell::new(Directories::new()));
        let active = visible.clone();
        let events = changes.clone();
        cx.spawn_in(w, async move |this, cx| {
            while let Ok(first) = events.recv().await {
                if !active.borrow().contains_key(&first) {
                    continue;
                }
                let mut dirty = vec![first];
                // Debounce name/size/mtime bursts but make progress during a
                // sustained transfer. Sleep only when there was an event.
                for _ in 0..BURST_WINDOWS {
                    cx.background_executor().timer(QUIET).await;
                    if events.is_closed() {
                        return;
                    }
                    let mut more = false;
                    for _ in 0..2 {
                        let Ok(key) = events.try_recv() else {
                            break;
                        };
                        if active.borrow().contains_key(&key) {
                            more = true;
                            if !dirty.contains(&key) {
                                dirty.push(key);
                            }
                        }
                    }
                    if !more {
                        break;
                    }
                }
                if dirty.iter().any(|k| active.borrow().contains_key(k))
                    && this.update_in(cx, |s, w, cx| refresh(s, w, cx)).is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            requests,
            changes,
            visible,
        }
    }

    pub(super) fn set(&mut self, paths: Vec<String>) {
        let desired = visible(paths);
        if self.visible.borrow().keys().eq(desired.keys()) {
            return;
        }
        *self.visible.borrow_mut() = desired.clone();
        let _ = self.requests.force_send(desired);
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
