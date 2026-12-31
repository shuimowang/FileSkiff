use super::*;
const PIXELS: usize = 20 * 1024 * 1024;
// Windows may return no icon while a file is being created or a Shell
// extension is starting. Retry only visible misses. After three retries
// wait for a later interaction (or an explicit refresh), never poll forever.
pub(super) struct Miss {
    at: Instant,
    attempts: u8,
}
impl Icons {
    fn missed(&mut self, path: String, now: Instant) {
        let attempts = self
            .failed
            .get(&path)
            .map_or(1, |m| m.attempts.saturating_add(1));
        let ms = match attempts {
            1 => 110,
            2 => 450,
            3 => 1800,
            _ => 30000,
        };
        self.failed.insert(
            path,
            Miss {
                at: now + Duration::from_millis(ms),
                attempts,
            },
        );
    }
    fn needs_art(&mut self, path: &str, visible: bool, now: Instant) -> bool {
        let Some((stamp, _)) = self.wanted.get(path) else {
            return false;
        };
        if self.stamps.get(path) == Some(stamp) || self.sent.get(path) == Some(stamp) {
            return false;
        }
        if let Some(m) = self.failed.get(path) {
            if !visible {
                return false;
            }
            if m.at > now {
                if m.attempts <= 3 {
                    self.retry_at = Some(self.retry_at.map_or(m.at, |due| due.min(m.at)));
                }
                return false;
            }
        }
        true
    }
}
fn signature(item: &Value, epoch: u64) -> String {
    let field = |k: &str| item[k].as_u64().map(|v| v.to_string()).unwrap_or_default();
    format!(
        "{}:{}:{}:{}:{epoch}",
        (item["isDir"] == true) as u8,
        field("modified"),
        field("size"),
        field("attributes")
    )
}
impl Scene {
    pub(super) fn refresh_icons(&mut self) {
        let _ = self.tx.try_send(json!({"op":"refreshSearches"}));
        self.icons.epoch = self.icons.epoch.wrapping_add(1);
        self.icons.failed.clear();
        self.reindex_art();
        self.next_bin = Instant::now();
        self.load();
        self.invalidate_all();
    }
    pub(super) fn reindex_art(&mut self) {
        let c = &mut self.icons;
        let old_wanted = std::mem::take(&mut c.wanted);
        c.order.clear();
        let rows = array(&self.data["groups"])
            .iter()
            .flat_map(|g| array(&g["items"]))
            .chain(self.stash.rows().iter().filter(|r| widgets::usable(r)))
            .chain(
                array(&self.data["layout"]["windows"])
                    .iter()
                    .filter(|w| w["kind"] == "activity")
                    .flat_map(|w| self.feed.rows(strval(w, "id")))
                    .filter(|r| widgets::usable(r)),
            );
        for item in rows {
            let Some(path) = item["path"].as_str() else {
                continue;
            };
            let stamp = signature(item, c.epoch);
            if c.stamps.get(path).is_some_and(|old| {
                old.rsplit_once(':').map(|x| x.0) != stamp.rsplit_once(':').map(|x| x.0)
            }) {
                c.images.remove(path);
                c.stamps.remove(path);
            }
            c.wanted
                .insert(path.to_owned(), (stamp, item["isDir"] == true));
        }
        c.stamps.retain(|path, _| c.wanted.contains_key(path));
        c.seen.retain(|path, _| c.wanted.contains_key(path));
        c.images
            .retain(|path, _| path == BIN || c.wanted.contains_key(path));
        c.failed.retain(|path, _| {
            c.wanted.contains_key(path) && c.wanted.get(path) == old_wanted.get(path)
        });
        for win in array(&self.data["layout"]["windows"]) {
            let ids = array(&win["ids"]);
            if ids.len() < 2 {
                continue;
            }
            let at = ids
                .iter()
                .position(|v| v == &win["selectedGroupId"])
                .unwrap_or(0);
            for i in [(at + 1) % ids.len(), (at + ids.len() - 1) % ids.len()] {
                if let Some(g) = array(&self.data["groups"])
                    .iter()
                    .find(|g| g["id"] == ids[i])
                {
                    for item in array(&g["items"]).iter().take(32) {
                        if c.order.len() >= 80 {
                            break;
                        }
                        let path = strval(item, "path");
                        if item["attributes"].as_u64().unwrap_or_default() & 0x441400 == 0
                            && !path.is_empty()
                            && !c.order.iter().any(|p| p == path)
                        {
                            c.order.push_back(path.into());
                        }
                    }
                }
            }
        }
    }
    pub(super) fn request_art(&mut self, visible: Vec<String>) {
        let c = &mut self.icons;
        c.tick = c.tick.wrapping_add(1);
        let mut paths = HashSet::new();
        let mut missing = VecDeque::new();
        let now = Instant::now();
        c.retry_at = None;
        for path in visible {
            if !paths.insert(path.clone()) {
                continue;
            }
            c.seen.insert(path.clone(), c.tick);
            if c.needs_art(&path, true, now) {
                missing.push_back(path);
            }
        }
        while self.icons.requests < 2 {
            let c = &mut self.icons;
            let warm = missing.is_empty();
            let mut entries = vec![];
            let mut keys = vec![];
            for _ in 0..if warm { 12 } else { 16 } {
                let Some(path) = (if warm {
                    c.order.pop_front()
                } else {
                    missing.pop_front()
                }) else {
                    break;
                };
                if !c.needs_art(&path, !warm, now) {
                    continue;
                }
                let Some((stamp, dir)) = c.wanted.get(&path) else {
                    continue;
                };
                c.sent.insert(path.clone(), stamp.clone());
                entries.push(json!({"path":path,"isDir":dir,"exact":true,"iconStamp":stamp}));
                keys.push((path, stamp.clone()));
            }
            if keys.is_empty() {
                if warm && !c.order.is_empty() {
                    continue;
                }
                break;
            }
            let fresh = keys.iter().any(|(p, _)| c.failed.contains_key(p));
            if self.send(
                json!({"op":"icons","entries":entries,"tile":true,"preload":warm,"fresh":fresh}),
                Reply::Icons(keys.clone()),
            ) {
                self.icons.requests += 1;
            } else {
                for (path, _) in keys {
                    self.icons.sent.remove(&path);
                    if !warm {
                        self.icons.missed(path.clone(), now);
                        self.icons.needs_art(&path, true, now);
                    }
                }
                break;
            }
        }
    }
    pub(super) fn icons_arrived(&mut self, batch: Vec<(String, String)>, data: Value) {
        let c = &mut self.icons;
        c.requests = c.requests.saturating_sub(1);
        let mut changed = HashSet::new();
        for (path, stamp) in batch {
            if c.sent.get(&path) != Some(&stamp) {
                continue;
            }
            c.sent.remove(&path);
            if !c.wanted.get(&path).is_some_and(|(s, _)| *s == stamp) {
                continue;
            }
            if let Some(bitmap) = data[&path].as_str().and_then(Bitmap::decode) {
                c.failed.remove(&path);
                c.images.insert(path.clone(), bitmap);
                c.stamps.insert(path.clone(), stamp);
                c.seen.entry(path.clone()).or_insert(0);
                changed.insert(path);
            } else {
                c.missed(path, Instant::now());
            }
        }
        let mut bytes = c.images.values().map(Bitmap::bytes).sum::<usize>();
        if bytes > PIXELS || c.images.len() > 512 {
            let mut oldest = c
                .seen
                .iter()
                .filter(|(path, n)| {
                    **n < c.tick && c.images.contains_key(*path) && path.as_str() != BIN
                })
                .map(|(p, n)| (*n, p.clone()))
                .collect::<Vec<_>>();
            oldest.sort_unstable();
            for (_, path) in oldest {
                if bytes <= PIXELS && c.images.len() <= 512 {
                    break;
                }
                if let Some(img) = c.images.remove(&path) {
                    bytes = bytes.saturating_sub(img.bytes());
                }
                c.seen.remove(&path);
                c.stamps.remove(&path);
            }
        }
        if !changed.is_empty() {
            for view in self.views.values_mut() {
                if view
                    .art
                    .as_ref()
                    .is_some_and(|v| v.visible.iter().any(|p| changed.contains(p)))
                {
                    view.art = None;
                }
            }
            for item in array(&self.group(DESK)["items"])
                .iter()
                .filter(|i| changed.contains(strval(i, "path")))
                .map(|i| strval(i, "id").to_owned())
                .collect::<Vec<_>>()
            {
                self.tiles.remove(&item);
            }
        }
        self.redraw = true;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_icon_misses_wake_only_for_visible_entries_and_stop() {
        let mut cache = Icons::default();
        let path = "broken.lnk";
        cache.wanted.insert(path.into(), ("v1".into(), false));
        let mut now = Instant::now();
        for ms in [110, 450, 1800] {
            cache.missed(path.into(), now);
            assert!(!cache.needs_art(path, false, now));
            assert_eq!(cache.retry_at, None);
            assert!(!cache.needs_art(path, true, now));
            now += Duration::from_millis(ms);
            assert_eq!(cache.retry_at.take(), Some(now));
            assert!(cache.needs_art(path, true, now));
        }
        cache.missed(path.into(), now);
        assert!(!cache.needs_art(path, true, now));
        assert_eq!(cache.retry_at, None);
        assert!(cache.needs_art(path, true, now + Duration::from_secs(31)));
    }

    #[test]
    fn visible_icon_recovers_without_input_after_an_empty_reply() {
        let (tx, rx) = mpsc::sync_channel(8);
        let mut scene = Scene::new(tx, true, 0, None);
        let _list = rx.try_recv().unwrap();
        let file = "test.txt";
        scene.icons.wanted.insert(file.into(), ("v".into(), false));
        scene.request_art(vec![file.into()]);
        let initial = rx.try_recv().unwrap();
        assert_eq!(initial["op"], "icons");
        scene.receive(json!({"id":initial["id_"],"data":{}}));
        scene.request_art(vec![file.into()]);
        let wake = scene.icons.retry_at.unwrap();
        scene.redraw = false;
        scene.next_bin = wake + Duration::from_secs(10);
        scene.tick(wake);
        assert!(scene.redraw);
        assert!(scene.icons.retry_at.is_none());
        scene.icons.failed.get_mut(file).unwrap().at = Instant::now();
        scene.request_art(vec![file.into()]);
        let retry = rx.try_recv().unwrap();
        assert_eq!(retry["fresh"], true);
        assert_eq!(retry["entries"][0]["path"], file);
        scene.request_art(vec![file.into()]);
        assert!(rx.try_recv().is_err());
    }
}
