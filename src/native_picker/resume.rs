// Session files belong to ordinary windows. An external selection, picker,
// or tray command must not replace the working set on the next normal start.
pub(super) struct SavedTab {
    left: Value,
    right: Option<Value>,
    active: bool,
    use_right: bool,
}

pub(super) fn restored_tabs(data: &Value, roots: &[String]) -> Vec<SavedTab> {
    let allowed = |side: &Value| {
        let Some(s) = side["path"].as_str() else {
            return false;
        };
        let p = Path::new(s);
        // Avoid blocking startup on a stale share. The directory reader
        // reports offline locations and the user can still navigate Up.
        p.is_absolute()
            && !s.contains('\0')
            && !p
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            && (roots.is_empty() || roots.iter().any(|base| p.starts_with(base)))
    };
    let index = data["active"].as_u64().unwrap_or_default() as usize;
    data["tabs"]
        .as_array()
        .into_iter()
        .flatten()
        .take(24)
        .enumerate()
        .filter_map(|(i, t)| {
            if !allowed(&t["left"]) {
                return None;
            }
            let right = (t["split"] == true && allowed(&t["right"])).then(|| t["right"].clone());
            Some(SavedTab {
                left: t["left"].clone(),
                use_right: right.is_some() && t["active"] == "right",
                right,
                active: i == index,
            })
        })
        .collect()
}

fn restore_side(b: &mut Browser, side: &Value) {
    b.sort = match side["sort"].as_str() {
        Some("size") => Sort::Size,
        Some("type") => Sort::Type,
        Some("modified" | "date" | "time") => Sort::Time,
        _ => Sort::Name,
    };
    b.reverse = side["descending"] == true;
    b.tile_edge = match side["viewMode"].as_str() {
        Some("list") => 20,
        Some("small") => 16,
        Some("medium") => 56,
        Some("large") => 96,
        _ => 0,
    };
}

struct SessionWriter {
    tx: std::sync::mpsc::Sender<SessionChange>,
    // Never queue entire snapshots behind slow disk access. At most one
    // uncommitted snapshot and one in-progress save are held at a time.
    latest: Arc<std::sync::Mutex<Option<Value>>>,
    last: u64,
    warned: bool,
}
enum SessionChange {
    Update,
    Flush(std::sync::mpsc::Sender<Result<(), String>>),
}
impl SessionWriter {
    fn start(
        storage: std::path::PathBuf,
        roots: Vec<String>,
        first: Value,
        last: u64,
    ) -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let latest = Arc::new(std::sync::Mutex::new(None::<Value>));
        let pending = latest.clone();
        std::thread::Builder::new()
            .name("fileskiff-session".into())
            .spawn(move || {
                let prefs = Preferences::new(storage, false);
                let mut state = favorites::load(&prefs, &roots).and_then(|mut v| {
                    v["tabs"] = first["tabs"].clone();
                    v["active"] = first["active"].clone();
                    prefs.begin(&v)?;
                    Ok(v)
                });
                drop(first);
                let mut seq = 1;
                let mut result = state.as_ref().map(|_| ()).map_err(Clone::clone);
                while let Ok(msg) = rx.recv() {
                    let next = pending.lock().unwrap_or_else(|e| e.into_inner()).take();
                    let changed = next.is_some();
                    if let Ok(v) = &mut state {
                        if let Some(mut latest) = next {
                            v["tabs"] = latest["tabs"].take();
                            v["active"] = latest["active"].take();
                            v["prefs"]["sidebarHidden"] = latest["sidebarHidden"].take();
                        }
                        // A previous write can fail transiently, e.g. if the
                        // profile is locked. Retry the most recent state on
                        // flush even if there has been no further navigation.
                        if changed || result.is_err() {
                            seq += 1;
                            result = prefs.save(seq, v).map(|_| ());
                        }
                    }
                    if let SessionChange::Flush(done) = msg {
                        let _ = done.send(result.clone());
                    }
                }
            })
            .ok()?;
        Some(Self {
            tx,
            latest,
            last,
            warned: false,
        })
    }
    fn submit(&mut self, next: Value, key: u64) {
        self.warned = false;
        self.last = key;
        let previous = self
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace(next);
        if previous.is_none() {
            let _ = self.tx.send(SessionChange::Update);
        }
    }
    fn finish(&self) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        if self.tx.send(SessionChange::Flush(tx)).is_ok()
            && let Ok(value) = rx.recv_timeout(Duration::from_millis(900))
        {
            return value;
        }
        Err(t(
            "设置保存失败，请稍后重试。",
            "Could not save settings. Try again later.",
        )
        .into())
    }
}
impl Workspace {
    fn restore_tabs(
        &mut self,
        base: &Session,
        tabs: Vec<SavedTab>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut index = 0;
        for tab in tabs {
            let mut left = base.clone();
            left.path = tab.left["path"].as_str().unwrap().to_owned();
            let right = tab.right.as_ref().map(|side| launch::Target {
                folder: side["path"].as_str().unwrap().to_owned(),
                ..Default::default()
            });
            if tab.active {
                index = self.tabs.len();
            }
            // Restore tab identities and layout before doing I/O. activate()
            // starts both visible panes, even if the active split is on the right.
            self.push_tab(left, right, InitialRead::WhenShown, w, cx);
            let current = self.tabs.last_mut().unwrap();
            current.use_right = tab.use_right;
            current
                .left
                .view
                .update(cx, |b, _| restore_side(b, &tab.left));
            if let (Some(r), Some(side)) = (&current.right, tab.right) {
                r.view.update(cx, |b, _| restore_side(b, &side));
            }
        }
        self.activate(index, self.tabs[index].use_right, w, cx);
    }
    fn snapshot(&self, cx: &App) -> Value {
        let side = |p: &Pane| {
            let b = p.view.read(cx);
            let sort = match b.sort {
                Sort::Name => "name",
                Sort::Time => "modified",
                Sort::Size => "size",
                Sort::Type => "type",
            };
            let mode = match b.tile_edge {
                20 => "list",
                16 => "small",
                56 => "medium",
                96 => "large",
                _ => "details",
            };
            json!({"path":b.session.path,"sort":sort,"descending":b.reverse,"viewMode":mode})
        };
        let tabs=self.tabs.iter().map(|tab|{
            let left=side(&tab.left);
            let right=tab.right.as_ref().map(side).unwrap_or_else(||left.clone());
            json!({"left":left,"right":right,"split":tab.split,"active":if tab.use_right{"right"}else{"left"}})
        }).collect::<Vec<_>>();
        json!({"tabs":tabs,"active":self.active,"sidebarHidden":!self.rail})
    }
    fn session_key(&self, cx: &App) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (self.active, self.rail, self.tabs.len()).hash(&mut h);
        for tab in &self.tabs {
            (tab.split, tab.use_right).hash(&mut h);
            for pane in tab.panes() {
                let b = pane.view.read(cx);
                (
                    b.session.path.as_str(),
                    b.sort as u8,
                    b.reverse,
                    b.tile_edge,
                )
                    .hash(&mut h);
            }
        }
        h.finish()
    }
    fn persist(&mut self, cx: &App) {
        if self.persistence.is_none() || self.tabs.is_empty() {
            return;
        }
        let key = self.session_key(cx);
        if self.persistence.as_ref().is_some_and(|w| w.last != key) {
            let next = self.snapshot(cx);
            self.persistence.as_mut().unwrap().submit(next, key);
        }
    }
}

#[cfg(test)]
mod session_tests {
    use super::{SessionWriter, restored_tabs};
    use serde_json::{Value, json};
    #[test]
    fn flush_keeps_the_latest_tabs_after_a_temporary_save_failure() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("settings.json");
        let snapshot = |n| json!({"active":0,"tabs":[{"left":{"path":format!(r"D:\file{n}")}}],"sidebarHidden":n%2!=0});
        let initial =
            json!({"active":0,"tabs":snapshot(0)["tabs"],"prefs":{"theme":"light"},"favorites":[]});
        let write = |v: &Value| std::fs::write(&file, serde_json::to_vec(v).unwrap()).unwrap();
        let read = || serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap();
        write(&initial);
        let mut writer =
            SessionWriter::start(temp.path().to_owned(), vec![], snapshot(0), 0).unwrap();
        writer.finish().unwrap();
        for n in 1..=500 {
            writer.submit(snapshot(n), n);
        }
        writer.finish().unwrap();
        assert_eq!(read()["tabs"], snapshot(500)["tabs"]);
        std::fs::write(&file, b"{incomplete").unwrap();
        writer.submit(snapshot(501), 501);
        assert!(writer.finish().is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{incomplete");
        let mut concurrent = initial;
        concurrent["prefs"]["theme"] = "dark".into();
        write(&concurrent);
        writer.finish().unwrap();
        let saved = read();
        assert_eq!(saved["tabs"], snapshot(501)["tabs"]);
        assert_eq!(saved["prefs"]["sidebarHidden"], true);
        assert_eq!(saved["prefs"]["theme"], "dark");
    }
    #[test]
    fn restore_active_split_tabs_and_confine_to_scope() {
        let value = json!({"tabs":[{"left":{"path":r"D:\qa\a"},"right":{"path":r"D:\elsewhere"},"split":true},{"left":{"path":r"D:\qa\b"},"right":{"path":r"D:\qa\c"},"active":"right","split":true},{"left":{"path":r"D:\qa\..\elsewhere"}}],"active":1});
        let result = restored_tabs(&value, &[r"D:\qa".into()]);
        assert_eq!(result.len(), 2);
        assert!(result[0].right.is_none());
        assert!(result[1].active && result[1].use_right);
    }
}
