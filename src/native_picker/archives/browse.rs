//! Browser state is independent from disk navigation. The archive index owns
//! stable ids, even for implicit directories. Sorting never changes those ids.
use super::super::inspector::Inspector;
use super::*;

// A generic Shell "open" would route back into this archive when FileSkiff
// is the user's default. Keep application choice in Windows.
fn choose_archive_app(path: &str, owner: isize) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{OAIF_EXEC, OPENASINFO, SHOpenWithDialog};
    let _apartment = crate::thumbnails::Apartment::new().map_err(|e| e.to_string())?;
    let value = path.encode_utf16().chain([0]).collect::<Vec<_>>();
    let info = OPENASINFO {
        pcszFile: value.as_ptr(),
        pcszClass: std::ptr::null(),
        oaifInFlags: OAIF_EXEC,
    };
    // SAFETY: The buffer remains valid for the duration of the modal dialog.
    let status = unsafe { SHOpenWithDialog(owner as _, &info) };
    if status >= 0 || status as u32 == 0x800704c7 {
        // user cancelled
        Ok(())
    } else {
        Err(windows::core::Error::from_hresult(windows::core::HRESULT(status)).to_string())
    }
}
#[derive(Default)]
pub(super) struct Listing {
    pub(super) path: String,
    pub(super) term: String,
    pub(super) shown: Vec<usize>,
    pub(super) cursor: Option<usize>,
    pub(super) scroll: UniformListScrollHandle,
    pub(super) preview: Option<Entity<Inspector>>,
    pub(super) searching: bool,
    pub(super) unlock_only: bool,
    anchor: Option<usize>,
    pub(super) browsing: bool,
    revision: u64,
}
fn visible(rows: &[Member], directory: &str, term: &str) -> Vec<usize> {
    let needle = term.trim().to_lowercase();
    let prefix = if directory.is_empty() {
        String::new()
    } else {
        format!("{directory}/")
    };
    rows.iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let relative = item.path.strip_prefix(&prefix)?;
            let fits = if needle.is_empty() {
                !relative.contains('/')
            } else {
                relative
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            };
            fits.then_some(i)
        })
        .collect()
}
impl Listing {
    pub(super) fn at<'a>(&self, rows: &'a [Member]) -> Option<&'a Member> {
        rows.get(*self.shown.get(self.cursor?)?)
    }
    fn reset(&mut self, shown: Vec<usize>) {
        self.shown = shown;
        self.scroll = UniformListScrollHandle::new();
        self.searching = false;
        self.cursor = (self.browsing && !self.shown.is_empty()).then_some(0);
        self.anchor = None;
    }
    pub(super) fn relist(&mut self, entries: &[Member]) {
        self.revision = self.revision.wrapping_add(1);
        self.reset(visible(entries, &self.path, &self.term));
    }
}
impl Browser {
    pub(in super::super) fn browse_archive(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.archive_start(true, w, cx);
        if let Some(d) = self.archives.draft.as_mut() {
            d.listing.browsing = true;
        }
    }
    pub(super) fn filter_members(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.archives.draft.as_mut().filter(|d| d.extract) else {
            return;
        };
        let term = self.archives.filter.read(cx).value().trim().to_owned();
        let list = &mut d.listing;
        if list.term == term {
            return;
        }
        list.term = term.clone();
        list.revision = list.revision.wrapping_add(1);
        let revision = list.revision;
        list.searching = true;
        list.cursor = None;
        list.shown.clear();
        let path = list.path.clone();
        let source = d.entries.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(85))
                .await;
            if !this
                .read_with(cx, |s, _| {
                    s.archives.draft.as_ref().is_some_and(|d| {
                        d.listing.revision == revision && Arc::ptr_eq(&source, &d.entries)
                    })
                })
                .unwrap_or(false)
            {
                return;
            }
            let snapshot = source.clone();
            let shown = cx
                .background_spawn(async move { visible(&snapshot, &path, &term) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(d) = s.archives.draft.as_mut()
                    && d.listing.revision == revision
                    && Arc::ptr_eq(&source, &d.entries)
                {
                    d.listing.reset(shown);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    pub(super) fn member_go(&mut self, path: String, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.archives.draft.as_mut() else {
            return;
        };
        let list = &mut d.listing;
        let old = std::mem::replace(&mut list.path, path);
        list.term.clear();
        list.browsing = true;
        list.relist(&d.entries);
        if let Some(i) = list.shown.iter().position(|i| d.entries[*i].path == old) {
            list.cursor = Some(i);
            list.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
        self.focus.focus(w, cx);
        self.archives
            .filter
            .update(cx, |i, cx| i.set_value("", w, cx));
        cx.notify();
    }
    pub(super) fn member_up(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.archives.draft.as_ref() else {
            return;
        };
        let path = d
            .listing
            .path
            .rsplit_once('/')
            .map_or("", |(p, _)| p)
            .to_owned();
        self.member_go(path, w, cx);
    }
    pub(super) fn member_choose(
        &mut self,
        pos: usize,
        toggle: bool,
        range: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.archives.draft.as_mut() else {
            return;
        };
        let list = &mut d.listing;
        let Some(&idx) = list.shown.get(pos) else {
            return;
        };
        let id = d.entries[idx].id;
        if range {
            let anchor = list.anchor.or(list.cursor).unwrap_or(pos);
            if !toggle {
                d.selected.clear();
            }
            for i in anchor.min(pos)..=anchor.max(pos) {
                d.selected.insert(d.entries[list.shown[i]].id);
            }
        } else {
            list.anchor = Some(pos);
            if toggle {
                if !d.selected.insert(id) {
                    d.selected.remove(&id);
                }
            } else {
                d.selected.clear();
                d.selected.insert(id);
            }
        }
        list.cursor = Some(pos);
        self.focus.focus(w, cx);
        cx.notify();
    }
    pub(super) fn member_all(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.archives.draft.as_mut() {
            for &i in &d.listing.shown {
                d.selected.insert(d.entries[i].id);
            }
            self.focus.focus(w, cx);
            cx.notify();
        }
    }
    pub(super) fn open_member(&mut self, pos: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.archives.draft.as_mut() else {
            return;
        };
        let Some(&idx) = d.listing.shown.get(pos) else {
            return;
        };
        let item = &d.entries[idx];
        d.listing.cursor = Some(pos);
        d.listing
            .scroll
            .scroll_to_item(pos, ScrollStrategy::Nearest);
        if item.folder {
            let path = item.path.clone();
            d.selected.remove(&item.id);
            return self.member_go(path, w, cx);
        }
        let Some(stamp) = &d.stamp else { return };
        let secret = self.archives.secret.read(cx).value();
        if item.encrypted && !d.saved && secret.is_empty() {
            self.focus_input(&self.archives.secret, w, cx);
            return;
        }
        let mut args = json!({"path":d.paths[0],"archiveStamp":stamp,"id":item.id});
        if d.locked {
            args["password"] = json!(secret.to_string());
            args["remember"] = json!(d.remember);
        }
        if let Some(snapshot) = &d.shelf {
            args["shelf"] = snapshot.clone();
        }
        let home = if self.session.roots.is_empty() {
            crate::get_profile()
        } else {
            self.session.storage.clone()
        };
        // Only a virtual row for the inspector. Never pass the name or
        // archive-relative path to ShellExecute or to disk preview handlers.
        let row = Row {
            name: item.path.rsplit('/').next().unwrap_or_default().to_owned(),
            path: item.path.clone(),
            dir: false,
            bytes: item.bytes,
            size_known: true,
            modified: Default::default(),
            shelf: None,
        };
        let dark = self.session.dark;
        self.focus.focus(w, cx);
        let autoplay = self.session.options.autoplay;
        d.listing.preview =
            Some(cx.new(|cx| Inspector::for_member(row, dark, autoplay, args, home, cx)));
        cx.notify();
    }
    pub(super) fn preview_step(&mut self, next: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.archives.draft else {
            return;
        };
        let Some(pos) = d.listing.cursor else { return };
        let file = |i: &usize| !d.entries[d.listing.shown[*i]].folder;
        let new = if next {
            (pos + 1..d.listing.shown.len()).find(file)
        } else {
            (0..pos).rev().find(file)
        };
        if let Some(n) = new {
            self.open_member(n, w, cx);
        }
    }
    pub(super) fn dismiss_member(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.archives.draft {
            d.listing.preview = None;
        }
        self.focus.focus(w, cx);
        cx.notify();
    }
    pub(super) fn archive_default(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.archives.draft else {
            return;
        };
        let path = d.paths[0].clone();
        let shelf = d.shelf.clone();
        let choose_app = d.choose_app;
        let owner = placement::hwnd(w).unwrap_or_default();
        self.archive_close(w, cx);
        self.perform_job(
            t("打开", "Open"),
            "",
            false,
            move || {
                let _guard = if let Some(request) = shelf {
                    Some(crate::shelf::hold(
                        &json!({"shelf":request}),
                        std::slice::from_ref(&path),
                    )?)
                } else {
                    None
                };
                // Re-check in the worker in case the default changed while
                // the archive stayed open.
                if choose_app || crate::shell_menu::association::is_default(Path::new(&path)) {
                    choose_archive_app(&path, owner)
                } else {
                    files::open(&path)
                }
            },
            cx,
        );
    }
    pub(super) fn member_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.archives.draft else {
            return;
        };
        if let Some(preview) = d.listing.preview.clone() {
            let Some(event) = preview.read(cx).preview_event(e, w, cx) else {
                return;
            };
            let e = event.as_ref();
            let key = e.keystroke.key.as_str();
            if preview.update(cx, |i, cx| i.full_key(e, w, cx)) {
                return;
            }
            match key {
                "escape" | "space" if !e.is_held => self.dismiss_member(w, cx),
                "left" | "right" => self.preview_step(key == "right", w, cx),
                _ => {}
            }
            cx.stop_propagation();
            return;
        }
        let filtering = self.archives.filter.read(cx).focus_handle(cx).is_focused(w);
        let password = self.archives.secret.read(cx).focus_handle(cx).is_focused(w);
        let Some(mapped) = keys::route(e, cx, |scope, slot| {
            scope == keys::Scope::Main
                && self.focus.is_focused(w)
                && matches!(slot, "Space" | "Alt+↑" | "Backspace")
        }) else {
            return;
        };
        let e = mapped.as_ref();
        let key = e.keystroke.key.as_str();
        let m = e.keystroke.modifiers;
        let list = &d.listing;
        let pos = list.cursor;
        let n = list.shown.len();
        match key {
            "escape" => {
                if !e.is_held {
                    if !list.term.is_empty() {
                        self.member_go(list.path.clone(), w, cx)
                    } else {
                        self.archive_close(w, cx)
                    }
                }
            }
            "f" if m.control && d.stamp.is_some() => self.focus_input(&self.archives.filter, w, cx),
            "enter" if e.is_held => {}
            "enter" if password => {
                self.archives.draft.as_mut().unwrap().listing.unlock_only = true;
                self.archive_request(TaskKind::Verify, w, cx);
            }
            "enter"
                if !m.control
                    && (filtering || self.focus.is_focused(w))
                    && (filtering || pos.is_some() || list.browsing && d.stamp.is_some()) =>
            {
                if n > 0 {
                    self.open_member(pos.unwrap_or(0), w, cx);
                }
            }
            "enter" if !list.searching && !(d.stamp.is_some() && d.entries.is_empty()) => {
                self.archive_apply(w, cx)
            }
            "down" if filtering && n > 0 => {
                self.archives.draft.as_mut().unwrap().listing.cursor = Some(0);
                self.focus.focus(w, cx);
                cx.notify();
            }
            _ if !self.focus.is_focused(w) => return,
            "a" if m.control => self.member_all(w, cx),
            "backspace" | "up" if (key == "backspace" || m.alt) && !list.path.is_empty() => {
                self.member_up(w, cx)
            }
            "space" if !e.is_held && n > 0 => {
                let i = pos.unwrap_or(0);
                if m.control {
                    self.member_choose(i, true, false, w, cx)
                } else {
                    self.open_member(i, w, cx);
                }
            }
            "down" | "up" | "home" | "end" if n > 0 => {
                let i = match key {
                    "home" => 0,
                    "end" => n - 1,
                    "down" => pos.map_or(0, |x| (x + 1).min(n - 1)),
                    _ => pos.unwrap_or(0).saturating_sub(1),
                };
                if m.shift {
                    if let Some(d) = self.archives.draft.as_mut() {
                        d.listing.anchor.get_or_insert(pos.unwrap_or(i));
                    }
                    self.member_choose(i, m.control, true, w, cx);
                }
                let list = &mut self.archives.draft.as_mut().unwrap().listing;
                list.cursor = Some(i);
                list.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use super::{Member, visible};
    #[test]
    fn hierarchical_filter_stays_in_the_chosen_subtree() {
        let items: Vec<_> = [
            "a",
            "a/图.PNG",
            "a/2026",
            "a/2026/照片.png",
            "a2/照片.png",
            "a.txt",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Member {
            id: (8 - i) as u64,
            path: name.into(),
            folder: i == 0 || i == 2,
            bytes: 0,
            encrypted: false,
        })
        .collect();
        assert_eq!(visible(&items, "", ""), [0, 5]);
        assert_eq!(visible(&items, "a", ""), [1, 2]);
        assert_eq!(visible(&items, "a", "pNg"), [1, 3]);
        assert_eq!(visible(&items, "a/2026", "照片"), [3]);
        assert!(visible(&items, "a2", "图").is_empty());
    }
}
