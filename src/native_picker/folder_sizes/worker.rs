//! One low-priority enumerator for the whole workspace. Both panes can
//! subscribe to one walk. No path I/O or cache file access runs on GPUI.
use super::{
    Reading,
    cache::Cache,
    unix_now,
    walk::{self, Progress, Scan},
};
use async_channel::Sender;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const ACTIVE: usize = 4;
const SETTLE: Duration = Duration::from_millis(155);

pub(super) struct Reply {
    pub index: usize,
    pub value: Reading,
}
pub(super) struct Plan {
    pub rows: Vec<(usize, String)>,
    pub out: Sender<Reply>,
    pub force: bool,
}
pub(super) struct Service(mpsc::Sender<Plan>);
impl gpui::Global for Service {}
impl Service {
    pub fn start(storage: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = thread::Builder::new()
            .name("fileskiff-folder-size".into())
            .spawn(move || {
                use windows_sys::Win32::System::Threading::{
                    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                };
                unsafe {
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                run(&storage, rx);
            });
        Self(tx)
    }
    pub fn send(&self, plan: Plan) -> bool {
        self.0.send(plan).is_ok()
    }
}

struct Job {
    path: PathBuf,
    start: Instant,
    force: bool,
    listeners: Vec<(usize, Sender<Reply>)>,
    scan: Option<Scan>,
    probed: bool,
    stamp: u64,
    last_update: Option<Instant>,
}
impl Job {
    fn send(&self, value: Reading) {
        for (index, out) in &self.listeners {
            let _ = out.try_send(Reply {
                index: *index,
                value,
            });
        }
    }
    fn needed(&self) -> bool {
        self.listeners.iter().any(|(_, tx)| !tx.is_closed())
    }
    fn step(&mut self, cache: &mut Cache) -> bool {
        if self.scan.is_none() {
            let Some(stamp) = walk::stamp(&self.path) else {
                self.send(Reading::Unavailable);
                return true;
            };
            if self.force {
                cache.invalidate(&self.path)
            } else if let Some((bytes, at)) = cache.get(&self.path, stamp) {
                self.send(Reading::Complete { bytes, at });
                return true;
            }
            self.stamp = stamp;
            self.scan = Some(Scan::new(&self.path));
        }
        let listeners = &self.listeners;
        let result = self
            .scan
            .as_mut()
            .unwrap()
            .step(|| listeners.iter().all(|(_, out)| out.is_closed()));
        match result {
            Progress::Cancelled => (),
            Progress::Unavailable => self.send(Reading::Unavailable),
            Progress::Continue { bytes } => {
                if self
                    .last_update
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(400))
                {
                    self.last_update = Some(Instant::now());
                    self.send(Reading::Running(bytes));
                }
                return false;
            }
            Progress::Complete { bytes, partial } => {
                if partial || walk::stamp(&self.path) != Some(self.stamp) {
                    self.send(Reading::Partial(bytes));
                } else {
                    let at = unix_now();
                    cache.put(&self.path, self.stamp, bytes, at);
                    self.send(Reading::Complete { bytes, at });
                }
            }
        }
        true
    }
}

// Keep a partially completed walk when scrolling leaves its row visible.
// A forced refresh supersedes even an in-flight result for the same path.
fn merge(queue: &mut VecDeque<Job>, plan: Plan) {
    if plan.out.is_closed() {
        return;
    }
    let now = Instant::now();
    for job in &mut *queue {
        job.listeners
            .retain(|(_, out)| !out.same_channel(&plan.out) && !out.is_closed());
    }
    for (index, path) in plan.rows {
        let path = PathBuf::from(path);
        let job = if let Some(pos) = queue.iter().position(|j| j.path == path) {
            &mut queue[pos]
        } else {
            queue.push_back(Job {
                path,
                start: now + SETTLE,
                force: false,
                listeners: vec![],
                scan: None,
                probed: false,
                stamp: 0,
                last_update: None,
            });
            queue.back_mut().unwrap()
        };
        if plan.force && !job.force {
            job.scan = None;
            job.probed = false;
            job.force = true;
            job.last_update = None;
            job.start = now;
        }
        job.listeners.push((index, plan.out.clone()));
    }
    queue.retain(Job::needed);
}

fn run(storage: &Path, rx: mpsc::Receiver<Plan>) {
    let mut queue = VecDeque::<Job>::new();
    let mut cache = Cache::new(storage);
    let mut flushed = Instant::now();
    loop {
        if queue.is_empty() || flushed.elapsed() >= Duration::from_secs(2) {
            cache.flush();
            flushed = Instant::now();
        }
        if queue.is_empty() {
            let Ok(plan) = rx.recv() else { break };
            merge(&mut queue, plan);
        }
        while let Ok(p) = rx.try_recv() {
            merge(&mut queue, p);
        }
        queue.retain(Job::needed);
        if queue.is_empty() {
            continue;
        }
        let now = Instant::now();
        let full = queue.iter().filter(|j| j.scan.is_some()).count() >= ACTIVE;
        if let Some(i) = queue
            .iter()
            .position(|j| j.start <= now && (!full || j.scan.is_some() || !j.probed))
        {
            let mut job = queue.remove(i).unwrap();
            // Even when all retained walks are busy, give each new folder
            // one slice so small siblings and cache hits are not starved.
            let probe = full && job.scan.is_none();
            if !job.step(&mut cache) {
                if probe {
                    job.scan = None;
                    job.probed = true;
                }
                job.start = Instant::now() + Duration::from_millis(6);
                queue.push_back(job);
            }
        } else {
            let wake = queue
                .iter()
                .filter(|j| !full || j.scan.is_some() || !j.probed)
                .map(|j| j.start)
                .min()
                .unwrap();
            match rx.recv_timeout(wake.saturating_duration_since(now)) {
                Ok(plan) => merge(&mut queue, plan),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
        }
    }
    cache.flush();
}
