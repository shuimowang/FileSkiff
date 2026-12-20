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
    last: u64,
}
enum SessionChange {
    Update(Value),
    Flush(std::sync::mpsc::Sender<Result<(), String>>),
}
impl SessionWriter {
    fn start(session: &Session, first: Value) -> Option<Self> {
        let storage = session.storage.clone();
        let roots = session.roots.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("fileskiff-session".into())
            .spawn(move || {
                let prefs = Preferences::new(storage, false);
                let mut state = favorites::load(&prefs, &roots);
                if let Ok(v) = &mut state {
                    v["initial"] = true.into();
                    v["tabs"] = first["tabs"].clone();
                    v["active"] = first["active"].clone();
                    prefs.note(1, v);
                    v.as_object_mut().unwrap().remove("initial");
                }
                let mut seq = 1;
                let mut result = state.as_ref().map(|_| ()).map_err(Clone::clone);
                while let Ok(msg) = rx.recv() {
                    let mut ack = None;
                    if let SessionChange::Update(mut latest) = msg {
                        // Coalesce a burst of tab changes without starving the
                        // final flush on an immediate close.
                        while let Ok(next) = rx.try_recv() {
                            match next {
                                SessionChange::Update(v) => latest = v,
                                SessionChange::Flush(done) => {
                                    ack = Some(done);
                                    break;
                                }
                            }
                        }
                        if let Ok(v) = &mut state {
                            v["tabs"] = latest["tabs"].take();
                            v["active"] = latest["active"].take();
                            v["prefs"]["sidebarHidden"] = latest["sidebarHidden"].take();
                            seq += 1;
                            result = prefs.save(seq, v).map(|_| ());
                        }
                    } else if let SessionChange::Flush(done) = msg {
                        ack = Some(done)
                    }
                    if let Some(done) = ack {
                        let _ = done.send(result.clone());
                    }
                }
            })
            .ok()?;
        Some(Self { tx, last: 0 })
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
            self.push(left, right, w, cx);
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
    fn persist(&mut self, cx: &App) {
        use std::hash::{Hash, Hasher};
        if self.persistence.is_none() || self.tabs.is_empty() {
            return;
        }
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
        let key = h.finish();
        let writer = self.persistence.as_mut().unwrap();
        if writer.last == key {
            return;
        }
        let first = writer.last == 0;
        writer.last = key;
        if !first {
            let tx = writer.tx.clone();
            let _ = tx.send(SessionChange::Update(self.snapshot(cx)));
        }
    }
}

#[cfg(test)]
mod session_tests {
    use super::restored_tabs;
    use serde_json::json;
    #[test]
    fn restore_active_split_tabs_and_confine_to_scope() {
        let value = json!({"tabs":[{"left":{"path":r"D:\qa\a"},"right":{"path":r"D:\elsewhere"},"split":true},{"left":{"path":r"D:\qa\b"},"right":{"path":r"D:\qa\c"},"active":"right","split":true},{"left":{"path":r"D:\qa\..\elsewhere"}}],"active":1});
        let result = restored_tabs(&value, &[r"D:\qa".into()]);
        assert_eq!(result.len(), 2);
        assert!(result[0].right.is_none());
        assert!(result[1].active && result[1].use_right);
    }
}
