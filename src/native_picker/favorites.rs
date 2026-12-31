//! A shared, read-only view until the user explicitly changes a pin.
//! The same merge protocol as the full UI preserves tabs, background flags,
//! other applications' unknown preferences and concurrent edits.
use super::{
    view::{Palette, icon_button},
    *,
};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Pins {
    keys: HashSet<String>,
    sidebar: Vec<(String, String)>,
}
#[derive(Default)]
struct Shared {
    current: Option<Pins>,
    writing: bool,
    generation: u64,
    error: Option<String>,
}
#[derive(Default)]
struct Profiles(HashMap<PathBuf, Entity<Shared>>);
impl Global for Profiles {}

fn key(path: &str) -> String {
    files::path_key(Path::new(path))
}

pub(super) fn load(prefs: &Preferences, roots: &[String]) -> Result<Value, String> {
    let (value, error) = prefs.load();
    if let Some(err) = error {
        return Err(err);
    }
    if !value.is_null() {
        return Ok(value);
    }
    let initial = if roots.is_empty() {
        crate::import_favorites(&files::locations(), roots)
    } else {
        roots
            .iter()
            .map(|path| json!({"name":Row::folder(path.clone()).name,"path":path,"kind":"folder"}))
            .collect()
    };
    Ok(json!({"active":0,"tabs":[],"prefs":{"setupPending":true},"favorites":initial}))
}

fn change(storage: &Path, roots: &[String], path: &str, add: bool) -> Result<(), String> {
    let dir = Path::new(path);
    if !dir.is_absolute()
        || (!roots.is_empty()
            && !roots
                .iter()
                .any(|r| Path::new(&key(path)).starts_with(key(r))))
        || (add && !dir.is_dir())
    {
        return Err(t(
            "当前文件夹不可访问。",
            "The current folder is inaccessible.",
        )
        .into());
    }
    edit_pins(storage, roots, |rows| {
        let requested = key(path);
        let matches = |item: &Value| item["path"].as_str().is_some_and(|s| key(s) == requested);
        if add == rows.iter().any(matches) {
            return false;
        }
        if add {
            rows.push(
                json!({"name":Row::folder(path.to_owned()).name,"path":path,"kind":"folder"}),
            );
        } else {
            rows.retain(|item| !matches(item));
        }
        true
    })
}

fn edit_pins(
    storage: &Path,
    roots: &[String],
    edit: impl FnOnce(&mut Vec<Value>) -> bool,
) -> Result<(), String> {
    let prefs = Preferences::new(storage.to_owned(), true);
    let mut base = load(&prefs, roots)?;
    // Record the in-memory baseline without publishing it. A second window
    // can change the profile before save() acquires the per-profile lock.
    prefs.begin(&base)?;
    let rows = base["favorites"]
        .as_array_mut()
        .ok_or_else(|| t("设置正忙。", "Settings are busy.").to_string())?;
    if !edit(rows) {
        return Ok(());
    }
    prefs.save(2, &base).map(drop)
}

// Re-resolve both endpoints under the same merge protocol as pinning.
// Never reorder by stale row number or reconstruct a favorite from its label.
fn reorder(storage: &Path, roots: &[String], original: &str, target: &str) -> Result<(), String> {
    edit_pins(storage, roots, |rows| {
        let position = |path: &str| {
            let requested = key(path);
            rows.iter()
                .position(|r| r["path"].as_str().is_some_and(|p| key(p) == requested))
        };
        let (Some(from), Some(to)) = (position(original), position(target)) else {
            return false;
        };
        if from == to {
            return false;
        }
        let item = rows.remove(from);
        rows.insert(to, item);
        true
    })
}

enum Edit {
    Pin(String, bool),
    Explorer(String, bool, bool),
    Move(String, String),
}

#[derive(Clone)]
struct DragPin {
    path: String,
    title: String,
    storage: PathBuf,
    p: Palette,
}
impl Render for DragPin {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .bg(self.p.soft)
            .text_color(self.p.ink)
            .p_2()
            .max_w(px(218.))
            .truncate()
            .child(self.title.clone())
    }
}

fn snapshot(storage: &Path, roots: &[String]) -> Result<Pins, String> {
    let state = load(&Preferences::new(storage.to_owned(), true), roots)?;
    let keys = state["favorites"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["path"].as_str().map(key))
        .collect();
    Ok(Pins {
        keys,
        sidebar: if roots.is_empty() {
            state["favorites"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| {
                    let path = v["path"].as_str()?;
                    if !Path::new(path).is_absolute() {
                        return None;
                    }
                    let name = v["name"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| Row::folder(path.to_owned()).name);
                    Some((name, path.to_owned()))
                })
                .collect()
        } else {
            data::sidebar(storage, roots)
        },
    })
}

fn refresh(
    shared: &Entity<Shared>,
    storage: PathBuf,
    roots: Vec<String>,
    request: Option<Edit>,
    cx: &mut App,
) {
    // A shell request can arrive before the cold-start snapshot finishes.
    // A late initial read must not replace a just-published pin.
    let generation = shared.update(cx, |state, cx| {
        state.generation = state.generation.wrapping_add(1);
        if request.is_some() {
            state.writing = true;
            state.error = None;
            cx.notify();
        }
        state.generation
    });
    let target = shared.downgrade();
    let task = cx.background_executor().spawn(async move {
        let mut completed = None;
        let err = request.and_then(|edit| {
            match edit {
                Edit::Pin(path, add) => change(&storage, &roots, &path, add),
                Edit::Explorer(path, add, local) => crate::explorer_pins::set_pinned(&path, add)
                    .and_then(|()| {
                        completed = Some((path.clone(), add));
                        if !add && local {
                            change(&storage, &roots, &path, false)
                        } else {
                            Ok(())
                        }
                    }),
                Edit::Move(from, to) => reorder(&storage, &roots, &from, &to),
            }
            .err()
        });
        (snapshot(&storage, &roots), err, completed)
    });
    cx.spawn(async move |cx| {
        let (result, err, completed) = task.await;
        if let Some((path, add)) = completed {
            cx.update(|cx| windows_places::publish(path, add, cx));
        }
        let _ = target.update(cx, |state, cx| {
            if state.generation != generation {
                return;
            }
            state.writing = false;
            match result {
                Ok(data) => {
                    state.current = Some(data);
                    state.error = err;
                }
                Err(error) => {
                    state.error = Some(error);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

pub(super) struct State(Option<Entity<Shared>>);
impl State {
    pub(super) fn new(
        storage: &Path,
        roots: &[String],
        is_browser: bool,
        cx: &mut Context<Browser>,
    ) -> Self {
        if !is_browser {
            return Self(None);
        }
        let shared = if let Some(existing) = cx.default_global::<Profiles>().0.get(storage).cloned()
        {
            existing
        } else {
            let shared = cx.new(|_| Shared::default());
            cx.default_global::<Profiles>()
                .0
                .insert(storage.to_owned(), shared.clone());
            refresh(&shared, storage.to_owned(), roots.to_vec(), None, cx);
            shared
        };
        cx.observe(&shared, |pane, handle, cx| {
            let current = handle.read(cx);
            if let Some(pins) = &current.current {
                pane.sidebar.clone_from(&pins.sidebar);
            }
            if let Some(error) = &current.error {
                pane.error.clone_from(error);
            }
            cx.notify();
        })
        .detach();
        // A new tab also needs the sidebar when the shared snapshot is ready.
        if shared.read(cx).current.is_some() {
            let handle = shared.clone();
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |pane, cx| {
                    if let Some(pins) = &handle.read(cx).current {
                        pane.sidebar.clone_from(&pins.sidebar);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        Self(Some(shared))
    }
    pub(super) fn saving(&self, cx: &App) -> bool {
        self.0
            .as_ref()
            .is_some_and(|entity| entity.read(cx).writing)
    }
}

impl Browser {
    pub(super) fn pin_current_folder(&self, cx: &mut Context<Self>) -> bool {
        let Some(shared) = &self.favorites.0 else {
            return false;
        };
        if self.favorites.saving(cx) {
            return false;
        }
        // change() deduplicates against the current persisted list.
        refresh(
            shared,
            self.session.storage.clone(),
            self.session.roots.clone(),
            Some(self.favorite_edit(self.session.path.clone(), true, cx)),
            cx,
        );
        true
    }

    fn favorite_state(&self, cx: &App) -> Option<bool> {
        self.is_favorite_path(&self.session.path, cx)
    }
    pub(super) fn is_favorite_path(&self, path: &str, cx: &App) -> Option<bool> {
        let current = self.favorites.0.as_ref()?.read(cx);
        Some(
            current.current.as_ref()?.keys.contains(&key(path))
                || self.explorer_pin_state(path, cx)?,
        )
    }
    fn favorite_edit(&self, path: String, add: bool, cx: &App) -> Edit {
        if self.use_explorer_pins(&path, cx) {
            let local = self
                .favorites
                .0
                .as_ref()
                .and_then(|v| v.read(cx).current.as_ref())
                .is_some_and(|v| v.keys.contains(&key(&path)));
            Edit::Explorer(path, add, local)
        } else {
            Edit::Pin(path, add)
        }
    }
    pub(super) fn toggle_favorite(&mut self, cx: &mut Context<Self>) {
        if self.source.is_empty() {
            self.toggle_favorite_path(self.session.path.clone(), cx);
        }
    }
    pub(super) fn toggle_favorite_path(&mut self, path: String, cx: &mut Context<Self>) {
        if self.session.mode != Mode::Browse
            || self.favorites.saving(cx)
            || self.creating
            || self.ops.modal()
        {
            return;
        }
        let Some(add) = self.is_favorite_path(&path, cx).map(|set| !set) else {
            return;
        };
        let Some(shared) = &self.favorites.0 else {
            return;
        };
        refresh(
            shared,
            self.session.storage.clone(),
            self.session.roots.clone(),
            Some(self.favorite_edit(path, add, cx)),
            cx,
        );
    }
    pub(super) fn pin_drag(
        &self,
        row: Stateful<Div>,
        path: String,
        title: String,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        if self.is_favorite_path(&path, cx) != Some(true) || self.favorites.saving(cx) {
            return row;
        }
        let storage = self.session.storage.clone();
        let target = path.clone();
        row.on_drag(
            DragPin {
                path: path.clone(),
                title,
                storage: storage.clone(),
                p,
            },
            |d, _, _, cx| cx.new(|_| d.clone()),
        )
        .drag_over::<DragPin>(move |style, drag, _, _| {
            if drag.storage == storage && drag.path != target {
                style.bg(p.soft).border_b_2().border_color(p.active)
            } else {
                style
            }
        })
        .on_drop(cx.listener(move |s, drag: &DragPin, _, cx| {
            cx.stop_propagation();
            if drag.storage != s.session.storage || drag.path == path || s.favorites.saving(cx) {
                return;
            }
            if let Some(shared) = &s.favorites.0 {
                refresh(
                    shared,
                    s.session.storage.clone(),
                    s.session.roots.clone(),
                    Some(Edit::Move(drag.path.clone(), path.clone())),
                    cx,
                );
            }
        }))
    }

    pub(super) fn favorite_action(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let current = self.favorite_state(cx);
        let enabled = current.is_some() && !self.favorites.saving(cx) && self.source.is_empty();
        let pinned = current == Some(true);
        let hint = if pinned {
            t(
                "从常用位置移除当前文件夹",
                "Remove this folder from favorites",
            )
        } else {
            t("将当前文件夹添加到常用位置", "Add this folder to favorites")
        };
        icon_button(
            "favorite-current",
            if pinned { "\u{e735}" } else { "\u{e734}" },
            p,
        )
        .when(pinned, |d| {
            d.text_color(if self.session.dark {
                rgb(0xffd267)
            } else {
                rgb(0xb37500)
            })
        })
        .when(!enabled, |d| d.opacity(0.35).cursor_default())
        .tooltip(super::view::hint(hint, "Ctrl+D"))
        .when(enabled, |d| {
            d.on_click(cx.listener(|pane, _, _, cx| pane.toggle_favorite(cx)))
        })
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Preferences, change, load};
    use serde_json::json;
    #[test]
    fn reorder_moves_whole_records_and_ignores_stale_drag_targets() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path();
        let one = p.join("one");
        let other = p.join("other");
        let initial = json!({"prefs":{"unrelated":true},"active":0,"tabs":[],"favorites":[
            {"name":"custom","path":one,"color":"blue"},{"name":"other","path":other}]});
        std::fs::write(
            p.join("settings.json"),
            serde_json::to_vec(&initial).unwrap(),
        )
        .unwrap();
        let prefs = Preferences::new(p.to_owned(), true);
        super::reorder(p, &[], one.to_str().unwrap(), other.to_str().unwrap()).unwrap();
        let moved = load(&prefs, &[]).unwrap();
        assert_eq!(moved["favorites"][1], initial["favorites"][0]);
        assert_eq!(moved["prefs"], initial["prefs"]);
        super::reorder(p, &[], one.to_str().unwrap(), "gone").unwrap();
        assert_eq!(load(&prefs, &[]).unwrap(), moved);
    }

    #[test]
    fn unreadable_settings_are_never_replaced_by_favorites() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().display().to_string();
        let file = root.path().join("settings.json");
        std::fs::write(&file, b"partial settings").unwrap();
        assert!(change(root.path(), std::slice::from_ref(&folder), &folder, false).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"partial settings");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn single_pin_write_preserves_unknown_fields_and_session() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().to_owned();
        let root = profile.display().to_string();
        let child = profile.join("常用位置");
        std::fs::create_dir(&child).unwrap();
        let path = child.display().to_string();
        let roots = vec![root.clone()];
        let prefs = Preferences::new(profile.clone(), true);
        assert!(load(&prefs, &roots).is_ok());
        assert!(!profile.join("settings.json").exists());
        let old = json!({"prefs":{"x":2},"tabs":[{"left":{"path":root}}],"active":0,"favorites":[{"name":"root","path":root,"aliasColor":"blue"}],"extension":{"v":42},"background":{"winE":true}});
        std::fs::write(
            profile.join("settings.json"),
            serde_json::to_vec(&old).unwrap(),
        )
        .unwrap();
        change(&profile, &roots, &path, true).unwrap();
        change(&profile, &roots, &path, true).unwrap();
        assert_eq!(
            load(&prefs, &roots).unwrap()["favorites"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        change(&profile, &roots, &path, false).unwrap();
        assert_eq!(load(&prefs, &roots).unwrap(), old);
    }
}
