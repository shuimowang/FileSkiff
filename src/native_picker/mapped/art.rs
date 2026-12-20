//! Native desktop mappings keep decoded Shell artwork across tab changes.
//! The render pass performs no filesystem lookups or decoding. At most one
//! lane is used exclusively by speculative work, leaving room for newly
//! visible items even if a background Shell provider is slow.
use super::{Board, Item};
use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::{
    AnyElement, App, Context, FontWeight, Image, ImageFormat, RenderImage, SvgRenderer, div, img,
    prelude::*, px, rgb, rgba,
};
use serde_json::json;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    path::{Component, Path, Prefix},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const BATCH: usize = 6;
const LANES: usize = 2;
const VISIBLE_QUEUE: usize = 144;
const WARM_QUEUE: usize = 48;
const MAX_ENTRIES: usize = 384;
const MAX_BYTES: usize = 20 * 1024 * 1024;

type Bitmap = Arc<RenderImage>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Stamp {
    dir: bool,
    modified: i64,
    size: u64,
    attrs: u32,
}
impl Stamp {
    fn of(item: &Item) -> Self {
        Self {
            dir: item.dir,
            modified: item.modified,
            size: item.size,
            attrs: item.attrs,
        }
    }
    fn key(self, epoch: u64) -> String {
        // Match the normal desktop's Shell cache key on the initial load.
        let size = if self.dir {
            String::new()
        } else {
            self.size.to_string()
        };
        format!(
            "{}:{}:{size}:{}:{epoch}",
            self.dir as u8, self.modified, self.attrs
        )
    }
}

fn may_prime(path: &str, attrs: u32) -> bool {
    // Reject offline, recall-on-access and reparse items before enqueueing.
    // The Shell helper additionally checks the drive type on the worker.
    attrs & 0x441400 == 0
        && Path::new(path).is_absolute()
        && matches!(Path::new(path).components().next(),
            Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
}

struct Entry {
    stamp: Stamp,
    epoch: u64,
    bitmap: Option<Bitmap>,
    retry: Option<Instant>,
    touched: u64,
}
impl Entry {
    fn bytes(&self) -> usize {
        self.bitmap.as_ref().map_or(0, |im| {
            let s = im.size(0);
            s.width.0 as usize * s.height.0 as usize * 4
        })
    }
}

struct Job {
    path: String,
    stamp: Stamp,
    epoch: u64,
    serial: u64,
}
struct Pending {
    stamp: Stamp,
    serial: u64,
    visible: bool,
}

fn load(jobs: Vec<Job>, warm: bool, renderer: SvgRenderer) -> Vec<(Job, Option<Bitmap>)> {
    let entries = jobs
        .iter()
        .map(|j| {
            json!({
                "path":j.path, "isDir":j.stamp.dir, "exact":true,
                "iconStamp":j.stamp.key(j.epoch)
            })
        })
        .collect::<Vec<_>>();
    let values = crate::previews::icons(&json!({"tile":true,"preload":warm,"entries":entries}))
        .unwrap_or_default();
    jobs.into_iter()
        .map(|j| {
            let image = values[j.path.as_str()]
                .as_str()
                .and_then(|data| data.strip_prefix("data:image/png;base64,"))
                .and_then(|encoded| STANDARD.decode(encoded).ok())
                .and_then(|png| {
                    Image::from_bytes(ImageFormat::Png, png)
                        .to_image_data(renderer.clone())
                        .ok()
                });
            (j, image)
        })
        .collect()
}

#[derive(Default)]
struct Cache {
    ready: HashMap<String, Entry>,
    pending: HashMap<String, Pending>,
    visible: VecDeque<Job>,
    nearby: VecDeque<Job>,
    epoch: u64,
    tick: u64,
    bytes: usize,
    lanes: usize,
    warming: bool,
}
impl Cache {
    // Called only for a foreground listing. Keep the order of requests for
    // this directory, including rows beyond the first screen after a watcher
    // refresh. Already-running work can still populate the cache for Back.
    fn focus_directory(&mut self, first: &str) {
        let Some(dir) = Path::new(first).parent() else {
            return;
        };
        self.visible.retain(|job| {
            if Path::new(&job.path).parent() == Some(dir) {
                true
            } else {
                self.pending.remove(&job.path);
                false
            }
        });
    }
    fn invalidate(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.pending.clear();
        self.visible.clear();
        self.nearby.clear();
        // In-flight workers release their lane themselves; resetting lanes
        // here would let repeated F5 create an unbounded number of jobs.
    }

    fn cached(&mut self, path: &str, stamp: Stamp, warm: bool) -> Option<Bitmap> {
        self.tick = self.tick.wrapping_add(1);
        let mut shown = None;
        let mut valid = false;
        if let Some(entry) = self.ready.get_mut(path).filter(|e| e.stamp == stamp) {
            if !warm {
                entry.touched = self.tick;
            }
            valid =
                entry.epoch == self.epoch && entry.retry.is_none_or(|until| Instant::now() < until);
            shown = entry.bitmap.clone();
        }
        if let Some(active) = self.pending.get_mut(path) {
            if active.stamp == stamp {
                if !warm && !active.visible {
                    active.visible = true;
                    if let Some(pos) = self.nearby.iter().position(|j| j.path == path)
                        && let Some(job) = self.nearby.remove(pos)
                    {
                        self.push(job, false);
                    }
                }
                return shown;
            }
            // A speculative snapshot must never supersede a visible one.
            if warm && active.visible {
                return shown;
            }
            self.pending.remove(path);
            self.visible.retain(|j| j.path != path);
            self.nearby.retain(|j| j.path != path);
        }
        if !valid {
            let serial = self.tick;
            self.pending.insert(
                path.to_owned(),
                Pending {
                    stamp,
                    serial,
                    visible: !warm,
                },
            );
            self.push(
                Job {
                    path: path.to_owned(),
                    stamp,
                    epoch: self.epoch,
                    serial,
                },
                warm,
            );
        }
        shown
    }
    fn push(&mut self, job: Job, warm: bool) {
        let (queue, limit) = if warm {
            (&mut self.nearby, WARM_QUEUE)
        } else {
            (&mut self.visible, VISIBLE_QUEUE)
        };
        if queue.len() >= limit
            && let Some(old) = queue.pop_front()
        {
            self.pending.remove(&old.path);
        }
        queue.push_back(job);
    }
    fn batch(&mut self) -> Option<(Vec<Job>, bool)> {
        let warm = self.visible.is_empty();
        let pending = if warm {
            if self.warming || self.nearby.is_empty() {
                return None;
            }
            self.warming = true;
            &mut self.nearby
        } else {
            &mut self.visible
        };
        let count = BATCH.min(pending.len());
        Some((pending.drain(..count).collect(), warm))
    }
    fn complete(
        &mut self,
        job: Job,
        bitmap: Option<Bitmap>,
        warm: bool,
        mut discard: impl FnMut(Bitmap),
    ) -> bool {
        if self.epoch != job.epoch
            || !self
                .pending
                .get(&job.path)
                .is_some_and(|p| p.serial == job.serial)
        {
            return false;
        }
        let Some(ticket) = self.pending.remove(&job.path) else {
            return false;
        };
        if warm && bitmap.is_none() {
            // A warmed icon could have been intentionally skipped (e.g. mapped
            // drive). A visible item gets a normal request on the next render.
            return ticket.visible;
        }
        let mut old = self.ready.remove(&job.path);
        if let Some(entry) = &old {
            self.bytes -= entry.bytes();
        }
        let failed = bitmap.is_none();
        let bitmap = bitmap.or_else(|| {
            old.as_mut()
                .filter(|e| e.stamp == job.stamp)
                .and_then(|e| e.bitmap.take())
        });
        if let Some(outgoing) = old.and_then(|e| e.bitmap) {
            discard(outgoing);
        }
        self.tick = self.tick.wrapping_add(1);
        let entry = Entry {
            stamp: job.stamp,
            epoch: job.epoch,
            bitmap,
            touched: self.tick,
            retry: failed.then(|| Instant::now() + Duration::from_secs(5)),
        };
        self.bytes += entry.bytes();
        self.ready.insert(job.path, entry);
        while self.bytes > MAX_BYTES || self.ready.len() > MAX_ENTRIES {
            let Some(key) = self
                .ready
                .iter()
                .min_by_key(|(_, e)| e.touched)
                .map(|(path, _)| path.clone())
            else {
                break;
            };
            if let Some(evicted) = self.ready.remove(&key) {
                self.bytes -= evicted.bytes();
                if let Some(bitmap) = evicted.bitmap {
                    discard(bitmap);
                }
            }
        }
        ticket.visible
    }
}

#[derive(Default)]
pub(super) struct Art(Rc<RefCell<Cache>>);
impl Art {
    pub(super) fn icon(&self, item: &Item, side: f32, cx: &mut Context<Board>) -> AnyElement {
        let image = self
            .0
            .borrow_mut()
            .cached(&item.path, Stamp::of(item), false);
        self.pump(cx);
        match image {
            Some(image) => img(image).size(px(side)).flex_none().into_any_element(),
            None => fallback(item, side),
        }
    }
    pub(super) fn prime(&self, items: &[Item], nearby: bool, cx: &mut Context<Board>) {
        {
            let mut cache = self.0.borrow_mut();
            if !nearby && let Some(first) = items.first() {
                cache.focus_directory(&first.path);
            }
            for item in items.iter().take(if nearby { WARM_QUEUE / 2 } else { 36 }) {
                if nearby && !may_prime(&item.path, item.attrs) {
                    continue;
                }
                cache.cached(&item.path, Stamp::of(item), nearby);
            }
        }
        self.pump(cx);
    }
    pub(super) fn refresh(&self, cx: &mut Context<Board>) {
        self.0.borrow_mut().invalidate();
        cx.notify();
    }
    pub(super) fn clear(&self, cx: &mut App) {
        let mut cache = self.0.borrow_mut();
        cache.invalidate();
        for (_, entry) in cache.ready.drain() {
            if let Some(image) = entry.bitmap {
                cx.drop_image(image, None);
            }
        }
        cache.bytes = 0;
    }
    pub(super) fn resolved(&self, items: &[Item]) -> usize {
        let c = self.0.borrow();
        items
            .iter()
            .filter(|item| {
                c.ready
                    .get(&item.path)
                    .is_some_and(|r| r.stamp == Stamp::of(item) && r.bitmap.is_some())
            })
            .count()
    }
    fn pump(&self, cx: &mut Context<Board>) {
        let mut c = self.0.borrow_mut();
        let wanted = if c.visible.len() > BATCH || (c.warming && !c.visible.is_empty()) {
            LANES
        } else if !c.visible.is_empty() || !c.nearby.is_empty() {
            1
        } else {
            0
        };
        while c.lanes < wanted {
            c.lanes += 1;
            let state = Rc::downgrade(&self.0);
            let renderer = cx.svg_renderer();
            cx.spawn(async move |owner, cx| {
                while let Some(cache) = state.upgrade() {
                    let next = cache.borrow_mut().batch();
                    let Some((batch, warm)) = next else {
                        cache.borrow_mut().lanes -= 1;
                        break;
                    };
                    let decoder = renderer.clone();
                    drop(cache);
                    let outputs = cx
                        .background_spawn(async move { load(batch, warm, decoder) })
                        .await;
                    let Some(cache) = state.upgrade() else { break };
                    if owner
                        .update(cx, |_, cx| {
                            let mut c = cache.borrow_mut();
                            if warm {
                                c.warming = false;
                            }
                            let mut changed = false;
                            for (job, icon) in outputs {
                                changed |= c.complete(job, icon, warm, |bitmap| {
                                    cx.drop_image(bitmap, None)
                                });
                            }
                            if changed {
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
    }
}

fn fallback(item: &Item, side: f32) -> AnyElement {
    let shell = div()
        .size(px(side))
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    if item.dir {
        let w = side * 0.89;
        return shell
            .child(
                div()
                    .w(px(w))
                    .h(px(w * 0.76))
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w(px(w * 0.46))
                            .h(px(w * 0.31))
                            .rounded(px(w * 0.075))
                            .bg(rgb(0xe7a331)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(w * 0.12))
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .rounded(px(w * 0.075))
                            .bg(rgb(0xffbf44)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(w * 0.26))
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .rounded(px(w * 0.075))
                            .bg(rgb(0xffd567)),
                    ),
            )
            .into_any_element();
    }
    let letter = item
        .title
        .chars()
        .chain(item.name.chars())
        .find(|c| c.is_alphanumeric())
        .unwrap_or('·')
        .to_ascii_uppercase();
    const TINT: [u32; 6] = [0x166766, 0x3b5993, 0x704898, 0x8a4836, 0x516630, 0x905671];
    let hash = item
        .title
        .chars()
        .take(18)
        .fold(0usize, |h, v| h.wrapping_mul(31).wrapping_add(v as usize));
    shell
        .child(
            div()
                .size(px(side * 0.87))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(side * 0.19))
                .border_1()
                .border_color(rgba(0xffffff33))
                .bg(rgb(TINT[hash % TINT.len()]))
                .text_color(rgb(0xffffff))
                .text_size(px(side * 0.45))
                .font_weight(FontWeight::SEMIBOLD)
                .child(letter.to_string()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Bitmap, Cache, MAX_ENTRIES, Stamp, VISIBLE_QUEUE, WARM_QUEUE, may_prime};
    const FILE: Stamp = Stamp {
        modified: 2025,
        size: 12,
        dir: false,
        attrs: 32,
    };
    fn image() -> Bitmap {
        std::sync::Arc::new(gpui::RenderImage::new([image::Frame::new(
            image::RgbaImage::new(4, 4),
        )]))
    }

    #[test]
    fn same_path_retarget_and_refresh_races_are_isolated() {
        let mut c = Cache::default();
        let path = r"D:\Game\test.lnk";
        c.cached(path, FILE, false);
        let first = c.batch().unwrap().0.pop().unwrap();
        let newer = Stamp {
            modified: 2026,
            ..FILE
        };
        c.cached(path, newer, false);
        let latest = c.batch().unwrap().0.pop().unwrap();
        assert!(!c.complete(first, Some(image()), false, |_| panic!()));
        assert!(c.ready.is_empty());
        assert_eq!(c.pending.len(), 1);
        let bitmap = image();
        assert!(c.complete(latest, Some(bitmap.clone()), false, |_| panic!()));
        assert_eq!(c.bytes, 64);
        c.invalidate();
        let shown = c.cached(path, newer, false).unwrap();
        assert!(std::sync::Arc::ptr_eq(&shown, &bitmap));
        let before_refresh = c.batch().unwrap().0.pop().unwrap();
        c.invalidate();
        assert!(c.cached(path, newer, false).is_some());
        let replacement = c.batch().unwrap().0.pop().unwrap();
        assert!(!c.complete(before_refresh, Some(image()), false, |_| panic!()));
        let mut drops = 0;
        assert!(c.complete(replacement, Some(image()), false, |_| drops += 1));
        assert_eq!(drops, 1);
        assert_eq!(c.bytes, 64);
        assert!(c.cached(path, FILE, false).is_none());
    }

    #[test]
    fn visible_work_overtakes_prewarming_and_retries_preload_misses() {
        let mut c = Cache::default();
        for i in 0..5 {
            c.cached(&i.to_string(), FILE, true);
        }
        for _ in 0..5 {
            c.cached("3", FILE, false);
        }
        let (hot, warm) = c.batch().unwrap();
        assert!(!warm);
        assert_eq!(hot.len(), 1);
        assert_eq!(hot[0].path, "3");
        let (jobs, warm) = c.batch().unwrap();
        assert!(warm);
        assert_eq!(jobs.len(), 4);
        c.cached("1", FILE, false);
        let job = jobs.into_iter().find(|j| j.path == "1").unwrap();
        assert!(c.complete(job, None, true, |_| panic!()));
        c.cached("1", FILE, false);
        assert_eq!(c.visible.len(), 1);
        assert_eq!(c.visible[0].path, "1");
        assert!(!may_prime(r"\\host\share\test.lnk", 32));
        assert!(!may_prime(r"C:\cloud\a.docx", 0x401000));
        assert!(may_prime(r"D:\Game\a.lnk", 32));
    }

    #[test]
    fn switching_folders_retires_only_undispatched_obsolete_requests() {
        let mut c = Cache::default();
        c.cached(r"D:\Game\running.lnk", FILE, false);
        let running = c.batch().unwrap().0.pop().unwrap();
        c.cached(r"D:\Game\waiting.lnk", FILE, false);
        c.cached(r"D:\Code\scrolled.lnk", FILE, false);
        c.cached(r"D:\Tools\warm.lnk", FILE, true);
        c.focus_directory(r"D:\Code\first.lnk");
        c.cached(r"D:\Code\first.lnk", FILE, false);
        c.focus_directory(r"D:\Code\first.lnk");
        assert_eq!(c.visible.len(), 2);
        assert_eq!(c.visible[0].path, r"D:\Code\scrolled.lnk");
        assert_eq!(c.nearby[0].path, r"D:\Tools\warm.lnk");
        assert!(!c.pending.contains_key(r"D:\Game\waiting.lnk"));
        assert!(c.complete(running, Some(image()), false, |_| panic!()));
        assert!(c.cached(r"D:\Game\running.lnk", FILE, true).is_some());
    }

    #[test]
    fn large_mappings_bound_both_queues_and_release_evicted_images() {
        let mut c = Cache::default();
        for i in 0..1_000 {
            c.cached(&format!("warm-{i}"), FILE, true);
            c.cached(&i.to_string(), FILE, false);
        }
        assert_eq!(c.visible.len(), VISIBLE_QUEUE);
        assert_eq!(c.nearby.len(), WARM_QUEUE);
        assert_eq!(c.pending.len(), VISIBLE_QUEUE + WARM_QUEUE);
        c.invalidate();
        let mut drops = 0;
        for i in 0..MAX_ENTRIES + 12 {
            if i > 0 {
                assert!(c.cached("0", FILE, false).is_some());
            }
            c.cached(&i.to_string(), FILE, false);
            let job = c.batch().unwrap().0.pop().unwrap();
            c.complete(job, Some(image()), false, |_| drops += 1);
        }
        assert_eq!(drops, 12);
        assert_eq!(c.bytes, MAX_ENTRIES * 64);
        assert_eq!(c.ready.len(), MAX_ENTRIES);
        assert!(c.ready.contains_key("0"));
        assert!(!c.ready.contains_key("1"));
    }
}
