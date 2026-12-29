//! Quiet, in-session arrival hints. The desktop already watches the open
//! directories. Compare the listings it publishes, never poll files or emit a
//! second notification / automation event. Times are monotonic, not file dates.
use super::*;

const SETTLE: Duration = Duration::from_millis(1250);
const READ_AFTER: Duration = Duration::from_millis(2400);
const LIMIT: usize = 2048;

#[derive(Default)]
pub(super) struct Arrivals {
    pending: HashMap<String, Instant>,
    writing: HashMap<String, Instant>,
    unread: HashSet<String>,
}
const RECENT_WRITE: Duration = Duration::from_secs(8);
fn download(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        [
            "crdownload",
            "part",
            "partial",
            "download",
            "td",
            "downloading",
            "filepart",
        ]
        .iter()
        .any(|suffix| ext.eq_ignore_ascii_case(suffix))
    })
}
fn transient(name: &str) -> bool {
    download(name)
        || name.starts_with("~$")
        || name.starts_with(".qingyu-rename-")
        || name.rsplit_once('.').is_some_and(|(_, ext)| {
            ["tmp", "aria2"]
                .iter()
                .any(|suffix| ext.eq_ignore_ascii_case(suffix))
        })
}

impl Arrivals {
    fn observe(&mut self, before: &Value, after: &Value, now: Instant) {
        if before["path"] != after["path"]
            || after["path"].as_str().is_none_or(str::is_empty)
            || [before, after]
                .iter()
                .any(|g| !strval(g, "error").is_empty() || g["kind"] != "mapped")
        {
            *self = Self::default();
            return;
        }
        if before["items"] == after["items"] {
            return;
        }
        let old: HashMap<&str, &Value> = array(&before["items"])
            .iter()
            .map(|v| (strval(v, "id"), v))
            .collect();
        let mut next = Self::default();
        for item in array(&after["items"]) {
            let id = strval(item, "id");
            let name = strval(item, "name");
            if id.is_empty() {
                continue;
            }
            if transient(name) && item["isDir"] != true {
                if next.writing.len() < LIMIT && download(name) && !name.starts_with(".fileskiff-")
                {
                    if old.get(id).is_none_or(|prior| {
                        prior["modified"] != item["modified"] || prior["size"] != item["size"]
                    }) {
                        next.writing.insert(id.into(), now + RECENT_WRITE);
                    } else if let Some(&until) = self.writing.get(id) {
                        next.writing.insert(id.into(), until);
                    }
                }
                continue;
            }
            if next.unread.len() + next.pending.len() >= LIMIT {
                continue;
            }
            if let Some(prior) = old.get(id) {
                if self.unread.contains(id) {
                    next.unread.insert(id.to_owned());
                } else if let Some(&until) = self.pending.get(id) {
                    let stable =
                        prior["modified"] == item["modified"] && prior["size"] == item["size"];
                    next.pending
                        .insert(id.into(), if stable { until } else { now + SETTLE });
                }
            } else {
                next.pending.insert(id.into(), now + SETTLE);
            }
        }
        *self = next
    }
    fn settle(&mut self, now: Instant) -> bool {
        let before = (self.unread.len(), self.writing.len());
        self.writing.retain(|_, at| now < *at);
        self.pending.retain(|k, at| {
            if now < *at {
                true
            } else {
                self.unread.insert(k.clone());
                false
            }
        });
        (self.unread.len(), self.writing.len()) != before
    }
}

#[derive(Default)]
pub(super) struct Activity {
    tabs: HashMap<String, Arrivals>,
    due: Option<Instant>,
    reading: Option<(String, Instant)>,
}
impl Activity {
    pub(super) fn count(&self, g: &str) -> usize {
        self.tabs.get(g).map_or(0, |v| v.unread.len())
    }
    pub(super) fn downloads(&self, g: &str) -> usize {
        self.tabs.get(g).map_or(0, |v| v.writing.len())
    }
    pub(super) fn writing(&self, g: &str, k: &str) -> bool {
        self.tabs.get(g).is_some_and(|v| v.writing.contains_key(k))
    }
    pub(super) fn new_item(&self, g: &str, k: &str) -> bool {
        self.tabs.get(g).is_some_and(|v| v.unread.contains(k))
    }
    pub(super) fn clear(&mut self, ids: &[Value]) {
        for id in ids.iter().filter_map(Value::as_str) {
            self.tabs.remove(id);
        }
        self.plan();
    }
    pub(super) fn adopt(&mut self, prev: &Value, data: &Value, now: Instant) {
        let old: HashMap<_, _> = array(&prev["groups"])
            .iter()
            .map(|g| (strval(g, "id"), g))
            .collect();
        let enabled: HashSet<_> = array(&data["layout"]["windows"])
            .iter()
            .filter(|w| w["showArrivals"] != false)
            .flat_map(|w| array(&w["ids"]))
            .filter_map(Value::as_str)
            .collect();
        self.tabs.retain(|k, _| enabled.contains(k.as_str()));
        for g in array(&data["groups"]) {
            let key = strval(g, "id");
            if !enabled.contains(key) || g["kind"] != "mapped" {
                continue;
            }
            if let Some(prior) = old.get(key) {
                self.tabs
                    .entry(key.into())
                    .or_default()
                    .observe(prior, g, now);
            }
        }
        self.plan();
    }
    fn plan(&mut self) {
        self.due = self
            .tabs
            .values()
            .flat_map(|a| a.pending.values().chain(a.writing.values()))
            .copied()
            .min();
        if self
            .reading
            .as_ref()
            .is_some_and(|(g, _)| self.count(g) == 0)
        {
            self.reading = None
        }
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.due
            .into_iter()
            .chain(self.reading.as_ref().map(|v| v.1))
            .min()
    }
    fn update(&mut self, current: Option<&str>, now: Instant) -> bool {
        let mut dirty = false;
        if self.due.is_some_and(|t| now >= t) {
            for (g, tab) in &mut self.tabs {
                if tab.settle(now) {
                    dirty = true;
                    if Some(g.as_str()) == current {
                        self.reading = None
                    }
                }
            }
            self.plan();
        }
        let seen = current.filter(|g| self.count(g) > 0);
        if self.reading.as_ref().map(|v| v.0.as_str()) != seen {
            self.reading = seen.map(|g| (g.to_owned(), now + READ_AFTER));
        }
        if self.reading.as_ref().is_some_and(|v| now >= v.1)
            && let Some((g, _)) = self.reading.take()
            && let Some(tab) = self.tabs.get_mut(&g)
        {
            tab.unread.clear();
            dirty = true
        }
        dirty
    }
}
impl Scene {
    pub(super) fn tick_arrivals(&mut self, now: Instant) {
        // Only a deliberate visit to the visible contents counts. A header,
        // a drag across a tab, or a widget sitting under another app does not.
        let reading = self
            .hover
            .as_ref()
            .filter(|h| matches!(h, Hit::Body(_) | Hit::Item(..)))
            .filter(|h| {
                !h.window().is_empty()
                    && !self.hidden()
                    && !self.dragging
                    && !self.foreign
                    && !self.folded(h.window())
                    && self
                        .views
                        .get(h.window())
                        .is_some_and(|v| v.query.is_empty())
            })
            .map(|h| self.active(h.window()).to_owned());
        if self.activity.update(reading.as_deref(), now) {
            self.invalidate_all()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data(names: &[(&str, u64)], path: &str) -> Value {
        let rows = names
            .iter()
            .map(|(name, n)| json!({"id":name,"name":name,"size":n}))
            .collect::<Vec<_>>();
        json!({"groups":[{"id":"a","path":path,"kind":"mapped","items":rows}],"layout":{"windows":[{"ids":["a"]}]}})
    }
    #[test]
    fn quiet_until_stable_then_only_acknowledge_a_deliberate_visit() {
        let mut a = Activity::default();
        let before = data(&[("old", 1)], "a");
        let start = Instant::now();
        a.adopt(&Value::Null, &before, start);
        assert_eq!(a.deadline(), None);
        let tmp = data(
            &[("old", 2), ("bad.CrDownload", 1), ("~$foo", 1), ("test", 1)],
            "a",
        );
        a.adopt(&before, &tmp, start);
        assert_eq!(a.downloads("a"), 1);
        let done = data(&[("old", 3), ("test", 2)], "a");
        a.adopt(&tmp, &done, start + SETTLE / 2);
        assert_eq!(a.downloads("a"), 0);
        assert!(!a.update(None, start + SETTLE));
        let t = start + SETTLE * 2;
        assert!(a.update(Some("a"), t));
        assert_eq!(a.count("a"), 1);
        assert!(a.new_item("a", "test"));
        a.update(None, t + READ_AFTER / 2);
        assert!(!a.update(Some("b"), t + READ_AFTER));
        a.update(Some("a"), t + READ_AFTER);
        assert!(a.update(Some("a"), t + READ_AFTER * 2));
        assert_eq!(a.deadline(), None)
    }
    #[test]
    fn removed_and_retargeted_items_never_appear_as_arrivals() {
        let mut a = Activity::default();
        let t = Instant::now();
        let empty = data(&[], "a");
        let file = data(&[("1", 1)], "a");
        a.adopt(&empty, &file, t);
        a.adopt(&file, &empty, t);
        assert!(!a.update(None, t + SETTLE));
        a.adopt(&empty, &data(&[("2", 1)], "b"), t);
        assert_eq!(a.deadline(), None);
    }
}
