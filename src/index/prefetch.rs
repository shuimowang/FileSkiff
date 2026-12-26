//! Read-ahead is intentionally user-mode only. Per-volume Windows directory
//! handles still make every authorization decision. The optional service can
//! only affect ordering and buffer sizing, never which paths make it to SQLite.
use super::{Entry, ignored, scan};
use crate::enhanced::protocol;
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Work = (PathBuf, u8);
type Listing = io::Result<Option<(Vec<Entry>, Vec<(PathBuf, u64)>)>>;
type Reply = (PathBuf, Listing);
pub(super) type Row = (PathBuf, io::Result<Option<Vec<Entry>>>);
const FLIGHT: usize = 24;
const DENSE: u8 = 48;

pub(super) struct Queue {
    hints: Option<Arc<Vec<u8>>>,
    pending: VecDeque<Work>,
    submit: mpsc::Sender<Work>,
    results: mpsc::Receiver<Reply>,
    cancelled: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    running: usize,
    pub(super) guided: usize,
}

impl Drop for Queue {
    fn drop(&mut self) {
        // Dropping both channels also releases blocked sends and receives.
        self.cancelled.store(true, Ordering::Release);
    }
}

impl Queue {
    pub(super) fn start(
        root: &Path,
        excluded: &Path,
        private: &[PathBuf],
        hints: Option<Arc<Vec<u8>>>,
    ) -> io::Result<Self> {
        let (submit, work) = mpsc::channel::<Work>();
        let work = Arc::new(Mutex::new(work));
        // Do not queue a large number of materialized directories behind a slow writer.
        let (out, results) = mpsc::sync_channel(4);
        let cancelled = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        let using_mft = hints.is_some();
        for _ in 0..2 {
            let (work, output, cancelled) = (work.clone(), out.clone(), cancelled.clone());
            let (excluded, private) = (excluded.to_owned(), private.to_vec());
            threads.push(
                thread::Builder::new()
                    .name("skiff-folder-read".into())
                    .spawn(move || {
                        unsafe {
                            use windows_sys::Win32::System::Threading::{
                                GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
                            };
                            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                        }
                        loop {
                            let item = work.lock().unwrap_or_else(|e| e.into_inner()).recv();
                            let Ok((dir, estimate)) = item else {
                                break;
                            };
                            if cancelled.load(Ordering::Acquire) {
                                break;
                            }
                            let omit = |p: &Path| ignored(p, &excluded, &private);
                            let listing = if using_mft {
                                scan::planned(&dir, &omit, &cancelled, estimate as usize)
                            } else {
                                scan::directory(&dir, &omit, &cancelled).map(|opt| {
                                    opt.map(|entries| {
                                        let children = entries
                                            .iter()
                                            .filter(|e| {
                                                e.attributes & (scan::DIRECTORY | scan::REPARSE)
                                                    == scan::DIRECTORY
                                            })
                                            .map(|e| (PathBuf::from(&e.path), 0))
                                            .collect();
                                        (entries, children)
                                    })
                                })
                            };
                            if output.send((dir, listing)).is_err() {
                                break;
                            }
                        }
                    })?,
            );
        }
        let mut q = Self {
            hints,
            pending: VecDeque::from([(root.to_owned(), 0)]),
            submit,
            results,
            cancelled,
            threads,
            running: 0,
            guided: 0,
        };
        q.feed()?;
        Ok(q)
    }

    pub(super) fn ready_for_more(&self) -> bool {
        self.running > 0 || !self.pending.is_empty()
    }
    fn feed(&mut self) -> io::Result<()> {
        while self.running < FLIGHT {
            let Some(job) = self.pending.pop_front() else {
                break;
            };
            self.submit
                .send(job)
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
            self.running += 1;
        }
        Ok(())
    }

    pub(super) fn next(&mut self, stop: &AtomicBool) -> io::Result<Option<Row>> {
        if self.running == 0 {
            return Ok(None);
        }
        let (dir, listing) = loop {
            if stop.load(Ordering::Acquire) {
                return Ok(None);
            }
            match self.results.recv_timeout(Duration::from_millis(80)) {
                Ok(value) => break value,
                Err(mpsc::RecvTimeoutError::Timeout)
                    if self.threads.iter().all(|t| !t.is_finished()) =>
                {
                    continue;
                }
                _ => return Err(io::ErrorKind::BrokenPipe.into()),
            }
        };
        self.running -= 1;
        let listing = listing.map(|opt| {
            opt.map(|(entries, children)| {
                for (p, id) in children {
                    let size = self
                        .hints
                        .as_ref()
                        .filter(|_| id != 0)
                        .map_or(0, |h| h[protocol::slot(id)]);
                    // Dense folders can overlap many small reads in the other lane.
                    // A false positive just changes the queue order.
                    if size > 0 {
                        self.guided += 1;
                    }
                    if size >= DENSE {
                        self.pending.push_front((p, size));
                    } else {
                        self.pending.push_back((p, size));
                    }
                }
                entries
            })
        });
        self.feed()?;
        Ok(Some((dir, listing)))
    }
}
