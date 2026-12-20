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
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    rc::Rc,
    sync::Arc,
};

const SIDE: f32 = 20.;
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

struct Job {
    key: String,
    path: String,
    dir: bool,
}

type Icon = Option<Arc<RenderImage>>;

fn load(batch: Vec<Job>, renderer: SvgRenderer) -> Vec<(String, Icon)> {
    let entries: Vec<_> = batch
        .iter()
        .map(|job| json!({"path":job.path, "isDir":job.dir, "exact":job.dir}))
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
            (job.key, image)
        })
        .collect()
}

#[derive(Default)]
struct Cache {
    // Misses are cached too. Avoid retrying broken shortcuts on every frame.
    ready: HashMap<String, (u64, Icon)>,
    stamp: u64,
    pending: HashSet<String>,
    queue: VecDeque<Job>,
    workers: usize,
}

impl Cache {
    fn enqueue(&mut self, key: String, path: &str, dir: bool) -> bool {
        if !self.pending.insert(key.clone()) {
            return false;
        }
        // During fast scrolling discard the oldest off-screen work.
        if self.queue.len() == MAX_QUEUED
            && let Some(stale) = self.queue.pop_front()
        {
            self.pending.remove(&stale.key);
        }
        self.queue.push_back(Job {
            key,
            path: path.to_owned(),
            dir,
        });
        if self.workers < WORKERS && (self.workers == 0 || self.queue.len() >= BATCH) {
            self.workers += 1;
            true
        } else {
            false
        }
    }

    fn finish(&mut self, batch: Vec<(String, Icon)>, cx: &mut Context<Browser>) {
        for (key, icon) in batch {
            self.pending.remove(&key);
            self.stamp += 1;
            self.ready.insert(key, (self.stamp, icon));
        }
        while self.ready.len() > MAX_CACHED {
            let Some(key) = self
                .ready
                .iter()
                .min_by_key(|(_, (stamp, _))| *stamp)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some((_, Some(image))) = self.ready.remove(&key) {
                // Also reclaim the corresponding texture in the GPUI atlas.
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

    pub(super) fn trim_grid(&mut self, cx: &mut Context<Browser>) {
        let mut cache = self.0.borrow_mut();
        cache.ready.retain(|k, (_, image)| {
            if !k.starts_with("large:") {
                return true;
            }
            if let Some(image) = image.take() {
                cx.drop_image(image, None);
            }
            false
        });
        let stale: Vec<_> = cache
            .queue
            .iter()
            .filter(|job| job.key.starts_with("large:"))
            .map(|j| j.key.clone())
            .collect();
        cache.queue.retain(|job| !job.key.starts_with("large:"));
        for key in stale {
            cache.pending.remove(&key);
        }
    }
    pub(super) fn icon(&mut self, path: &str, dir: bool, cx: &mut Context<Browser>) -> AnyElement {
        self.sized(path, dir, SIDE, cx)
    }
    pub(super) fn sized(
        &mut self,
        path: &str,
        dir: bool,
        side: f32,
        cx: &mut Context<Browser>,
    ) -> AnyElement {
        let key = key(path, dir);
        let key = if side > SIDE {
            format!("large:{key}")
        } else {
            key
        };
        let start = {
            let mut cache = self.0.borrow_mut();
            cache.stamp += 1;
            let stamp = cache.stamp;
            if let Some((seen, icon)) = cache.ready.get_mut(&key) {
                *seen = stamp;
                return match icon {
                    Some(image) => img(image.clone())
                        .size(px(side))
                        .flex_none()
                        .into_any_element(),
                    None => fallback(path, dir, side),
                };
            }
            cache.enqueue(key, path, dir)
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
        fallback(path, dir, side)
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
    fn scrolling_deduplicates_visible_work_and_bounds_outstanding_requests() {
        let mut cache = Cache::default();
        assert!(cache.enqueue("a".into(), "a", true));
        assert!(!cache.enqueue("a".into(), "a", true));
        assert_eq!(cache.queue.len(), 1);
        for i in 0..MAX_QUEUED * 3 {
            cache.enqueue(i.to_string(), "folder", true);
        }
        assert_eq!(cache.workers, WORKERS);
        assert_eq!(cache.queue.len(), MAX_QUEUED);
        assert_eq!(cache.pending.len(), MAX_QUEUED);
        assert!(!cache.pending.contains("a"));
    }
}
