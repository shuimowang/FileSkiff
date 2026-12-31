//! Visible rows only. The rendering thread never opens files, calls the
//! shell, decodes PNGs or waits for a worker, even for a slow icon handler.
use super::Browser;
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{
    AnyElement, Image, ImageFormat, RenderImage, SvgRenderer, div, img, prelude::*, px, rgb,
};
use serde_json::json;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::Path,
    rc::Rc,
    sync::Arc,
};

pub(super) const SIDE: f32 = 20.;
const MAX_CACHED: usize = 320;
const MAX_QUEUED: usize = 96;
const BATCH: usize = 10;
const WORKERS: usize = 2;

// Only file types with a shared shell association can reuse one image.
// Folders may have custom icons, including special locations and drive roots.
fn key(path: &str, dir: bool) -> String {
    if dir {
        return format!("dir:{path}");
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "exe" | "ico" | "lnk" | "url" => format!("file:{path}"),
        _ => format!("ext:{ext}"),
    }
}

type Revision = (super::data::ModifiedTime, u64);

struct Job {
    key: String,
    path: String,
    dir: bool,
    revision: Option<Revision>,
    token: u64,
    fresh: bool,
}
struct Cached {
    seen: u64,
    revision: Option<Revision>,
    image: Icon,
    dirty: bool,
}
impl Cached {
    fn valid(&self, revision: Option<Revision>) -> bool {
        !self.dirty && self.revision == revision
    }
}

fn affected(key: &str, changed: &impl Fn(&str) -> bool, all_types: bool) -> bool {
    let key = key.strip_prefix("large:").unwrap_or(key);
    if let Some(path) = key
        .strip_prefix("dir:")
        .or_else(|| key.strip_prefix("file:"))
    {
        changed(path)
    } else {
        all_types
    }
}

type Icon = Option<Arc<RenderImage>>;

fn load(batch: Vec<Job>, renderer: SvgRenderer) -> Vec<(Job, Icon)> {
    let entries: Vec<_> = batch
        .iter()
        .map(|job| {
            let rev=job.revision.map(|(time,size)|format!("{time:?}:{size}"));
            json!({"path":job.path,"isDir":job.dir,"exact":job.dir,"fresh":job.fresh,"iconStamp":rev})
        })
        .collect();
    // Detail rows and tiles use different Shell image sizes. Keep the two
    // caches separate so enlarging a folder never stretches its 16px icon.
    let large = batch
        .first()
        .is_some_and(|job| job.key.starts_with("large:"));
    let icons =
        crate::previews::icons(&json!({"entries":entries,"tile":large})).unwrap_or_default();
    batch
        .into_iter()
        .map(|job| {
            let image = icons[job.path.as_str()]
                .as_str()
                .and_then(|s| s.strip_prefix("data:image/png;base64,"))
                .and_then(|s| STANDARD.decode(s).ok())
                .and_then(|bytes| {
                    Image::from_bytes(ImageFormat::Png, bytes)
                        .to_image_data(renderer.clone())
                        .ok()
                });
            (job, image)
        })
        .collect()
}

#[derive(Default)]
struct Cache {
    // Misses are cached too. Avoid retrying broken shortcuts on every frame.
    ready: HashMap<String, Cached>,
    stamp: u64,
    pending: HashMap<String, u64>,
    serial: u64,
    queue: VecDeque<Job>,
    workers: usize,
}

impl Cache {
    fn enqueue(
        &mut self,
        key: String,
        path: &str,
        dir: bool,
        revision: Option<Revision>,
        fresh: bool,
    ) -> bool {
        if self.pending.contains_key(&key) {
            return false;
        }
        if self.queue.len() == MAX_QUEUED
            && let Some(stale) = self.queue.pop_front()
        {
            self.pending.remove(&stale.key);
        }
        self.serial = self.serial.wrapping_add(1);
        self.pending.insert(key.clone(), self.serial);
        self.queue.push_back(Job {
            key,
            path: path.into(),
            dir,
            revision,
            token: self.serial,
            fresh,
        });
        if self.workers < WORKERS && (self.workers == 0 || self.queue.len() >= BATCH) {
            self.workers += 1;
            true
        } else {
            false
        }
    }
    fn invalidate(&mut self, changed: &impl Fn(&str) -> bool, all_types: bool) {
        for (key, value) in &mut self.ready {
            if affected(key, changed, all_types) {
                value.dirty = true;
            }
        }
        // A stale batch can finish after a replacement was enqueued under
        // the same path. Its token must neither paint nor cancel the new job.
        self.pending
            .retain(|key, _| !affected(key, changed, all_types));
        self.queue.retain(|job| self.pending.contains_key(&job.key));
    }
    fn accept(&mut self, job: &Job) -> bool {
        if self.pending.get(&job.key) != Some(&job.token) {
            return false;
        }
        self.pending.remove(&job.key);
        true
    }
    fn finish(&mut self, batch: Vec<(Job, Icon)>, cx: &mut Context<Browser>) {
        for (job, image) in batch {
            if !self.accept(&job) {
                continue;
            }
            self.stamp += 1;
            let value = Cached {
                seen: self.stamp,
                revision: job.revision,
                image,
                dirty: false,
            };
            if let Some(old) = self.ready.insert(job.key, value)
                && let Some(old) = old.image
            {
                cx.drop_image(old, None);
            }
        }
        while self.ready.len() > MAX_CACHED {
            let Some(key) = self
                .ready
                .iter()
                .min_by_key(|(_, value)| value.seen)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(old) = self.ready.remove(&key)
                && let Some(image) = old.image
            {
                cx.drop_image(image, None);
            }
        }
    }
}

pub(super) struct Icons(Rc<RefCell<Cache>>);

impl Icons {
    pub(super) fn new() -> Self {
        Self(Rc::default())
    }

    pub(super) fn invalidate(&mut self, changed: &impl Fn(&str) -> bool, all_types: bool) {
        self.0.borrow_mut().invalidate(changed, all_types);
    }
    pub(super) fn trim_grid(&mut self, cx: &mut Context<Browser>) {
        let mut cache = self.0.borrow_mut();
        cache.ready.retain(|k, value| {
            if !k.starts_with("large:") {
                return true;
            }
            if let Some(image) = value.image.take() {
                cx.drop_image(image, None);
            }
            false
        });
        cache.queue.retain(|j| !j.key.starts_with("large:"));
        cache.pending.retain(|key, _| !key.starts_with("large:"));
    }
    pub(super) fn icon(&mut self, path: &str, dir: bool, cx: &mut Context<Browser>) -> AnyElement {
        self.render(path, dir, SIDE, None, cx)
    }
    pub(super) fn place_icon(
        &mut self,
        path: &str,
        browse: bool,
        cx: &mut Context<Browser>,
    ) -> AnyElement {
        self.render(path, true, if browse { SIDE } else { 17. }, None, cx)
    }
    pub(super) fn row(
        &mut self,
        row: &super::data::Row,
        side: f32,
        cx: &mut Context<Browser>,
    ) -> AnyElement {
        self.render(
            &row.path,
            row.dir,
            side,
            Some((row.modified, row.bytes)),
            cx,
        )
    }
    fn render(
        &mut self,
        path: &str,
        dir: bool,
        side: f32,
        revision: Option<Revision>,
        cx: &mut Context<Browser>,
    ) -> AnyElement {
        let key = key(path, dir);
        // Shared extension icons must never oscillate between per-file stamps.
        let revision = revision.filter(|_| key.starts_with("file:"));
        let key = if side > SIDE {
            format!("large:{key}")
        } else {
            key
        };
        let paint = |icon: Icon| match icon {
            Some(image) => img(image).size(px(side)).flex_none().into_any_element(),
            None => fallback(path, dir, side),
        };
        let mut previous = None;
        let start = {
            let mut cache = self.0.borrow_mut();
            cache.stamp += 1;
            let stamp = cache.stamp;
            let mut fresh = false;
            if let Some(saved) = cache.ready.get_mut(&key) {
                saved.seen = stamp;
                if saved.valid(revision) {
                    return paint(saved.image.clone());
                }
                // Keep the last pixels during revalidation rather than flash a generic glyph.
                previous = saved.image.clone();
                fresh = true;
            }
            cache.enqueue(key, path, dir, revision, fresh)
        };
        if start {
            let state = Rc::downgrade(&self.0);
            let renderer = cx.svg_renderer();
            cx.spawn(async move |browser, cx| {
                while let Some(cache) = state.upgrade() {
                    let batch = {
                        let mut cache = cache.borrow_mut();
                        let large = cache
                            .queue
                            .front()
                            .is_some_and(|j| j.key.starts_with("large:"));
                        let n = cache
                            .queue
                            .iter()
                            .take(BATCH)
                            .take_while(|job| job.key.starts_with("large:") == large)
                            .count();
                        if n == 0 {
                            cache.workers -= 1;
                            break;
                        }
                        cache.queue.drain(..n).collect::<Vec<_>>()
                    };
                    let decoder = renderer.clone();
                    let images = cx
                        .background_spawn(async move { load(batch, decoder) })
                        .await;
                    if browser
                        .update(cx, |_, cx| {
                            cache.borrow_mut().finish(images, cx);
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
        paint(previous)
    }
}

fn fallback(path: &str, dir: bool, side: f32) -> AnyElement {
    let (glyph, color) = if dir && Path::new(path).parent().is_none() {
        ("\u{eda2}", 0x829bb2)
    } else if dir {
        ("\u{f12b}", 0xd99b2d)
    } else {
        ("\u{e7c3}", 0x8196ae)
    };
    div()
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .font_family("Segoe MDL2 Assets")
        .text_size(px(side * 0.8))
        .text_color(rgb(color))
        .child(glyph)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_type_sharing_preserves_distinct_shortcuts_folders_and_roots() {
        assert_eq!(key("A.PDF", false), key("B.pdf", false));
        assert_ne!(key("A.LNK", false), key("B.lnk", false));
        assert_ne!(key("A.exe", false), key("B.exe", false));
        assert_ne!(key("A", true), key("B", true));
        assert_ne!(key("C:\\", true), key("D:\\", true));
    }

    #[test]
    fn old_shell_reply_cannot_replace_new_icon_for_same_name() {
        let mut cache = Cache::default();
        let path = r"D:\folder\same.lnk";
        let small = key(path, false);
        let large = format!("large:{small}");
        cache.enqueue(small.clone(), path, false, None, false);
        let old = cache.queue.pop_front().unwrap();
        cache.enqueue(large.clone(), path, false, None, false);
        cache.enqueue("ext:txt".into(), "other.txt", false, None, false);
        cache.invalidate(&|name| name == path, false);
        assert!(!cache.pending.contains_key(&large));
        assert_eq!(cache.queue.len(), 1);
        assert_eq!(cache.queue[0].key, "ext:txt");
        cache.enqueue(small.clone(), path, false, None, true);
        let current = cache.queue.pop_back().unwrap();
        assert!(!cache.accept(&old));
        assert_eq!(cache.pending.get(&small), Some(&current.token));
        assert!(cache.accept(&current));
        cache.invalidate(&|_| false, true);
        assert!(cache.queue.is_empty());
    }

    #[test]
    fn manual_refresh_and_file_edit_do_not_share_negative_entries() {
        let mut cache = Cache::default();
        let version = Some((super::super::data::ModifiedTime::default(), 28));
        let item = || Cached {
            seen: 0,
            revision: version,
            image: None,
            dirty: false,
        };
        cache.ready.insert("large:file:A.ico".into(), item());
        cache.ready.insert("file:B.lnk".into(), item());
        cache.ready.insert("ext:txt".into(), item());
        assert!(cache.ready["large:file:A.ico"].valid(version));
        assert!(!cache.ready["file:B.lnk"].valid(None));
        cache.invalidate(&|path| path == "A.ico", false);
        assert!(!cache.ready["large:file:A.ico"].valid(version));
        assert!(cache.ready["file:B.lnk"].valid(version));
        assert!(cache.ready["ext:txt"].valid(version));
        cache.invalidate(&|_| true, true);
        assert!(cache.ready.values().all(|r| r.dirty));
    }

    #[test]
    fn scrolling_deduplicates_visible_work_and_bounds_outstanding_requests() {
        let mut cache = Cache::default();
        assert!(cache.enqueue("a".into(), "a", true, None, false));
        assert!(!cache.enqueue("a".into(), "a", true, None, false));
        assert_eq!(cache.queue.len(), 1);
        for i in 0..MAX_QUEUED * 3 {
            cache.enqueue(i.to_string(), "folder", true, None, false);
        }
        assert_eq!(cache.workers, WORKERS);
        assert_eq!(cache.queue.len(), MAX_QUEUED);
        assert_eq!(cache.pending.len(), MAX_QUEUED);
        assert!(!cache.pending.contains_key("a"));
    }
}
