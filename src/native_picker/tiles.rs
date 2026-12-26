//! One Shell thumbnail lane for the entire native window. Never stat a path,
//! construct a COM service or decode a bitmap from the GPUI render callback.
use super::{Browser, data::Row};
use crate::thumbnails::ThumbnailService;
use gpui::{AnyElement, App, Context, RenderImage, WeakEntity, img, prelude::*, px};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    rc::{Rc, Weak},
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const BATCH: usize = 8; // ThumbnailService::submit limit
const QUEUE: usize = 192;
const MAX_IMAGES: usize = 320;
const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    path: String,
    modified: super::data::ModifiedTime,
    bytes: u64,
    side: u16,
}
impl Key {
    fn new(row: &Row, edge: f32) -> Option<Self> {
        if row.dir {
            return None;
        }
        // Icon files have a dedicated frame reader. Do not overwrite a new
        // frame with a potentially stale thumbnail from the Shell cache.
        let path = Path::new(&row.name);
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("ico"))
            || !crate::thumbnails::supports_name(path)
        {
            return None;
        }
        Some(Self {
            path: row.path.clone(),
            modified: row.modified,
            bytes: row.bytes,
            side: if edge <= 56. { 96 } else { 192 },
        })
    }
}

type Bitmap = Arc<RenderImage>;
struct Stored {
    seen: u64,
    until: Instant,
    image: Option<Bitmap>,
}
impl Stored {
    fn bytes(&self) -> usize {
        self.image.as_ref().map_or(0, |im| {
            let size = im.size(0);
            size.width.0 as usize * size.height.0 as usize * 4
        })
    }
}

#[derive(Default)]
struct Pool {
    ready: HashMap<Key, Stored>,
    queue: VecDeque<(WeakEntity<Browser>, Key)>,
    in_flight: HashSet<Key>,
    // A file with preserved size and timestamp may change during a decode.
    // Never let the old result repopulate an invalidated cache entry.
    stale: HashSet<Key>,
    refresh: HashSet<String>,
    waiting: HashSet<WeakEntity<Browser>>,
    running: bool,
    stamp: u64,
    bytes: usize,
}
thread_local! {
    static SHARED: RefCell<Weak<RefCell<Pool>>> = const { RefCell::new(Weak::new()) };
}

async fn decode(keys: Vec<(Key, bool)>) -> Vec<(Key, Option<Bitmap>)> {
    static SERVICE: OnceLock<ThumbnailService> = OnceLock::new();
    let service = SERVICE.get_or_init(ThumbnailService::new);
    let side = keys[0].0.side;
    let paths = keys
        .iter()
        .map(|(k, refresh)| (k.path.clone(), *refresh))
        .collect();
    let (tx, rx) = async_channel::bounded(1);
    let result = if service
        .submit(paths, side, move |res| {
            let _ = tx.try_send(res);
        })
        .is_ok()
    {
        rx.recv()
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut images = result.into_iter();
    keys.into_iter()
        .map(|(key, _)| {
            let image = images.next().flatten().and_then(|t| {
                let buf = image::RgbaImage::from_raw(t.width, t.height, t.bgra)?;
                Some(Arc::new(RenderImage::new([image::Frame::new(buf)])))
            });
            (key, image)
        })
        .collect()
}
impl Pool {
    fn batch(&mut self, cx: &App) -> Vec<(Key, bool)> {
        let mut jobs: Vec<(Key, bool)> = Vec::new();
        while jobs.len() < BATCH {
            let Some((owner, key)) = self.queue.pop_front() else {
                break;
            };
            if !owner.read_with(cx, |b, _| b.visible).unwrap_or(false) {
                continue;
            }
            if self.ready.contains_key(&key) {
                continue;
            }
            if jobs.first().is_some_and(|(head, _)| head.side != key.side) {
                self.queue.push_front((owner, key));
                break;
            }
            self.waiting.insert(owner);
            if self.in_flight.insert(key.clone()) {
                let refresh = self.refresh.remove(&key.path);
                jobs.push((key, refresh));
            }
        }
        self.running = !jobs.is_empty();
        jobs
    }
    fn discard(&mut self, key: &Key, cx: &mut App) {
        if let Some(old) = self.ready.remove(key) {
            self.bytes -= old.bytes();
            if let Some(data) = old.image {
                cx.drop_image(data, None);
            }
        }
    }
    fn finish(&mut self, results: Vec<(Key, Option<Bitmap>)>, cx: &mut App) {
        for (key, image) in results {
            self.in_flight.remove(&key);
            if self.stale.remove(&key) {
                continue;
            }
            // A second pane may have queued this same file behind our batch.
            self.waiting.extend(
                self.queue
                    .iter()
                    .filter(|(_, k)| k == &key)
                    .map(|(owner, _)| owner.clone()),
            );
            self.stamp += 1;
            let ttl = if image.is_some() { 60 } else { 3 };
            let item = Stored {
                image,
                seen: self.stamp,
                until: Instant::now() + Duration::from_secs(ttl),
            };
            self.bytes += item.bytes();
            self.ready.insert(key, item);
        }
        while self.ready.len() > MAX_IMAGES || self.bytes > MAX_BYTES {
            let Some(stale) = self
                .ready
                .iter()
                .min_by_key(|(_, v)| v.seen)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            self.discard(&stale, cx);
        }
    }
}

pub(super) struct Tiles {
    pool: Rc<RefCell<Pool>>,
    owner: Option<WeakEntity<Browser>>,
}
impl Tiles {
    pub(super) fn new() -> Self {
        let pool = SHARED.with(|cell| {
            let mut shared = cell.borrow_mut();
            if let Some(pool) = shared.upgrade() {
                return pool;
            }
            let pool = Rc::new(RefCell::new(Pool::default()));
            *shared = Rc::downgrade(&pool);
            pool
        });
        Self { pool, owner: None }
    }
    pub(super) fn invalidate(&mut self, changed: impl Fn(&str) -> bool, cx: &mut App) {
        let pool = &mut *self.pool.borrow_mut();
        let expired = pool
            .ready
            .keys()
            .filter(|k| changed(&k.path))
            .cloned()
            .collect::<Vec<_>>();
        // A scroll may never bring a dirty entry back. Keep the set bounded.
        if pool.refresh.len() + expired.len() + pool.in_flight.len() > 2 * (MAX_IMAGES + BATCH) {
            pool.refresh.clear();
        }
        for key in expired {
            pool.refresh.insert(key.path.clone());
            pool.discard(&key, cx);
        }
        pool.queue.retain(|(_, k)| !changed(&k.path));
        pool.stale
            .extend(pool.in_flight.iter().filter(|k| changed(&k.path)).cloned());
        pool.refresh
            .extend(pool.stale.iter().map(|k| k.path.clone()));
    }
    pub(super) fn begin_frame(&mut self) {
        if let Some(owner) = &self.owner {
            self.pool
                .borrow_mut()
                .queue
                .retain(|(pane, _)| pane != owner);
        }
    }
    pub(super) fn preview(
        &mut self,
        row: &Row,
        edge: f32,
        cx: &mut Context<Browser>,
    ) -> Option<AnyElement> {
        let key = Key::new(row, edge)?;
        let mut pool = self.pool.borrow_mut();
        pool.stamp += 1;
        let tick = pool.stamp;
        if let Some(value) = pool.ready.get_mut(&key) {
            if value.until > Instant::now() {
                value.seen = tick;
                return value.image.as_ref().map(|im| {
                    img(im.clone())
                        .size(px(edge))
                        .flex_none()
                        .into_any_element()
                });
            }
            pool.discard(&key, cx);
        }
        let owner = self.owner.get_or_insert_with(|| cx.weak_entity()).clone();
        if pool.in_flight.contains(&key) {
            pool.waiting.insert(owner);
            return None;
        }
        if pool.queue.len() >= QUEUE {
            pool.queue.pop_front();
        }
        pool.queue.push_back((owner, key));
        if pool.running {
            return None;
        }
        pool.running = true;
        drop(pool);
        let weak = Rc::downgrade(&self.pool);
        cx.spawn(async move |_, cx| {
            while let Some(cache) = weak.upgrade() {
                let batch = cx.update(|app| cache.borrow_mut().batch(app));
                if batch.is_empty() {
                    break;
                }
                let images = cx.background_spawn(decode(batch)).await;
                cx.update(|app| {
                    let owners = {
                        let mut cache = cache.borrow_mut();
                        cache.finish(images, app);
                        std::mem::take(&mut cache.waiting)
                    };
                    for owner in owners {
                        let _ = owner.update(app, |pane, cx| {
                            if pane.visible {
                                cx.notify();
                            }
                        });
                    }
                });
            }
        })
        .detach();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_fingerprints_include_dimensions_and_ignore_non_media() {
        let mut row = Row::folder(r"C:\folder\clip.MP4".into());
        assert!(Key::new(&row, 96.).is_none());
        row.dir = false;
        let key = Key::new(&row, 56.).unwrap();
        assert_eq!(key.side, 96);
        assert_eq!(Key::new(&row, 96.).unwrap().side, 192);
        row.modified = super::super::data::ModifiedTime::from_ms(Some(55));
        assert!(key != Key::new(&row, 56.).unwrap());
        row.modified = Default::default();
        row.bytes = 32;
        assert!(key != Key::new(&row, 56.).unwrap());
        row.name = "movie.mp4.exe".into();
        assert!(Key::new(&row, 96.).is_none());
    }
    #[test]
    fn panes_share_one_pool() {
        let (left, right) = (Tiles::new(), Tiles::new());
        assert!(Rc::ptr_eq(&left.pool, &right.pool));
    }
}
