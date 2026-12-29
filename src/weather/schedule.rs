//! One queue for every display. The desktop's existing heartbeat checks a
//! deadline only when a weather widget exists. No idle timer or service.
use super::{EXPIRES, Error, PERIOD, PROVIDER, Point, Report, cache};
use std::{collections::BTreeMap, path::Path};

#[derive(Default)]
pub(crate) struct Slot {
    pub report: Option<Report>,
    pub error: Option<Error>,
    pub busy: bool,
    next: u64,
    last: Option<u64>,
    failures: u8,
    pub stale: bool,
}
impl Slot {
    // Only a connection failure on the first request without any data
    // warrants an early retry. A provider limit has its own cooldown.
    pub(crate) fn retrying(&self) -> bool {
        self.report.is_none() && self.error == Some(Error::Offline) && self.failures == 1
    }
}
#[derive(Default)]
pub(crate) struct Schedule {
    slots: BTreeMap<Point, Slot>,
    version: u64,
    read_cache: bool,
    running: bool,
    wake: bool,
    pub requests: u64,
    pub reads: u64,
    pub cache_hits: u64,
}
pub(crate) struct Work {
    version: u64,
    task: Task,
}
enum Task {
    Load(Vec<Point>),
    Fetch(Point),
}
pub(crate) enum Response {
    Loaded(u64, Vec<(Point, Report)>),
    Fetched(u64, Point, Result<Report, Error>),
}
impl Work {
    pub(crate) fn perform(self, storage: &Path, online: bool) -> Response {
        match self.task {
            Task::Load(keys) => {
                Response::Loaded(self.version, cache::load(storage, &keys, super::now()))
            }
            Task::Fetch(point) => {
                let r = if online {
                    PROVIDER.forecast(point)
                } else {
                    Err(Error::Offline)
                };
                if let Ok(value) = &r {
                    cache::store(storage, point, value)
                }
                Response::Fetched(self.version, point, r)
            }
        }
    }
}

impl Schedule {
    pub(crate) fn configure(&mut self, specs: &[serde_json::Value]) {
        let mut keys = specs
            .iter()
            .filter_map(super::point)
            .take(super::MAX_PLACES)
            .collect::<Vec<_>>();
        keys.sort_unstable();
        keys.dedup();
        if self.slots.keys().copied().eq(keys.iter().copied()) {
            return;
        }
        self.version = self.version.wrapping_add(1);
        self.slots = keys
            .into_iter()
            .map(|k| {
                let mut slot = self.slots.remove(&k).unwrap_or_default();
                slot.busy = false;
                (k, slot)
            })
            .collect();
        self.read_cache = true;
        self.wake = true;
    }
    pub(crate) fn state(&self, key: Point) -> Option<&Slot> {
        self.slots.get(&key)
    }
    pub(crate) fn refresh(&mut self, key: Point, now: u64) -> bool {
        let Some(slot) = self.slots.get_mut(&key) else {
            return false;
        };
        let minimum = if slot.error.is_some() { 5 } else { 60 };
        if slot.busy
            || slot.last.is_some_and(|t| t <= now && now - t < minimum)
            || (slot.error == Some(Error::Limited) && now < slot.next)
        {
            return false;
        }
        slot.next = 0;
        self.wake = true;
        true
    }
    pub(crate) fn check_due(&self, heartbeat: bool) -> bool {
        !self.running && (self.wake || heartbeat && !self.slots.is_empty())
    }
    pub(crate) fn poll(&mut self, now: u64, visible: bool) -> Option<Work> {
        if self.running {
            return None;
        }
        self.wake = false;
        let task = if self.read_cache {
            self.read_cache = false;
            self.reads += 1;
            Task::Load(self.slots.keys().copied().collect())
        } else {
            if !visible {
                return None;
            }
            let (&key, slot) = self
                .slots
                .iter_mut()
                .filter(|(_, s)| now >= s.next || s.next - now > 3600)
                .min_by_key(|(_, s)| s.next)?;
            self.requests += 1;
            slot.last = Some(now);
            slot.busy = true;
            slot.stale = slot
                .report
                .as_ref()
                .is_some_and(|r| now < r.received || now >= r.refresh_at());
            if slot
                .report
                .as_ref()
                .is_some_and(|r| now < r.received || now - r.received >= EXPIRES)
            {
                slot.report = None
            }
            Task::Fetch(key)
        };
        self.running = true;
        Some(Work {
            version: self.version,
            task,
        })
    }
    pub(crate) fn failed_to_start(&mut self, now: u64) {
        self.running = false;
        for s in self.slots.values_mut().filter(|s| s.busy) {
            s.busy = false;
            s.error = Some(Error::Offline);
            s.next = now + 120;
            s.stale = true;
        }
    }
    pub(crate) fn finish(&mut self, msg: Response, now: u64) {
        self.running = false;
        self.wake = true;
        match msg {
            Response::Loaded(version, rows) if version == self.version => {
                for (point, report) in rows {
                    if let Some(s) = self.slots.get_mut(&point)
                        && s.report.is_none()
                        && s.last.is_none()
                    {
                        self.cache_hits += 1;
                        s.next = report.refresh_at();
                        s.stale = now >= s.next;
                        s.report = Some(report);
                    }
                }
            }
            Response::Fetched(version, key, result) if version == self.version => {
                let Some(s) = self.slots.get_mut(&key) else {
                    return;
                };
                s.busy = false;
                match result {
                    Ok(report) => {
                        s.next = report.refresh_at().max(now + 60);
                        s.error = None;
                        s.failures = 0;
                        s.stale = false;
                        s.report = Some(report);
                    }
                    Err(error) => {
                        s.error = Some(error);
                        s.stale = true;
                        let delay = if error == Error::Limited {
                            PERIOD
                        } else if error == Error::Offline && s.report.is_none() && s.failures == 0 {
                            5
                        } else {
                            (120 << s.failures.saturating_sub(1).min(4)).min(PERIOD)
                        };
                        s.failures = s.failures.saturating_add(1);
                        s.next = s
                            .report
                            .as_ref()
                            .map_or(now + delay, |r| (r.received + EXPIRES).min(now + delay));
                        if error == Error::Limited {
                            for other in self.slots.values_mut() {
                                if other.next <= now {
                                    other.next = now + delay;
                                    other.error = Some(error);
                                    other.stale = true;
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn hidden_outages_and_late_replies_do_not_poll_or_replace_another_city() {
        let a = json!({"kind":"weather","place":{"latitude":30.27,"longitude":120.15}});
        let b = json!({"kind":"weather","place":{"latitude":35.68,"longitude":139.69}});
        let mut q = Schedule::default();
        q.configure(&[a]);
        let load = q.poll(500, true).unwrap();
        q.finish(Response::Loaded(load.version, vec![]), 500);
        let pending = q.poll(501, true).unwrap();
        let Task::Fetch(p) = pending.task else {
            panic!()
        };
        q.configure(&[b]);
        q.finish(
            Response::Fetched(pending.version, p, Err(Error::Invalid)),
            502,
        );
        assert!(q.state(p).is_none());
        let cache = q.poll(502, true).unwrap();
        q.finish(Response::Loaded(cache.version, vec![]), 502);
        assert!(q.poll(9000, false).is_none());
        let live = q.poll(9001, true).unwrap();
        let Task::Fetch(new) = live.task else {
            panic!()
        };
        assert_ne!(p, new);
        q.finish(
            Response::Fetched(live.version, new, Err(Error::Limited)),
            9002,
        );
        assert!(!q.refresh(new, 9020));
        assert!(q.poll(9002 + PERIOD - 1, true).is_none());
        assert!(q.poll(9002 + PERIOD, true).is_some());
    }
    #[test]
    fn no_widget_no_io_duplicate_coordinates_coalesce_and_hidden_panels_pause() {
        let mut q = Schedule::default();
        let w = json!({"kind":"weather","place":{"latitude":23.3,"longitude":99.1}});
        let p = super::super::point(&w).unwrap();
        q.configure(&[json!({"ids":["docs"]})]);
        assert!(!q.check_due(true));
        q.configure(&[w.clone(), w]);
        assert_eq!(q.slots.len(), 1);
        let load = q.poll(10, false).unwrap();
        assert!(matches!(load.task, Task::Load(_)));
        q.finish(Response::Loaded(load.version, vec![]), 10);
        assert!(q.poll(10, false).is_none());
        let work = q.poll(10, true).unwrap();
        assert!(q.poll(11, true).is_none());
        assert!(!q.refresh(p, 12));
        q.finish(Response::Fetched(work.version, p, Err(Error::Offline)), 10);
        assert!(q.state(p).unwrap().retrying());
        assert!(q.poll(14, true).is_none());
        assert!(!q.refresh(p, 14));
        assert!(q.poll(15, false).is_none());
        let retry = q.poll(15, true).unwrap();
        q.finish(Response::Fetched(retry.version, p, Err(Error::Offline)), 16);
        assert!(!q.state(p).unwrap().retrying());
        assert!(q.poll(78, true).is_none());
        assert!(q.refresh(p, 80));
        let retry = q.poll(81, true).unwrap();
        q.configure(&[]);
        q.finish(Response::Fetched(retry.version, p, Err(Error::Invalid)), 85);
        assert!(q.state(p).is_none());
        assert!(matches!(q.poll(87, true).unwrap().task, Task::Load(_)));
        q.finish(Response::Loaded(q.version, vec![]), 88);
        assert!(q.poll(88, true).is_none());
        assert!(!q.check_due(true));
        assert_eq!(q.requests, 3);
    }
}
