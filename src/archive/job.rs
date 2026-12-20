use super::{Result, display};
use crate::i18n::t;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::{self, Read},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_JOBS: usize = 256;

struct Record {
    flag: Arc<AtomicBool>,
    started: bool,
    created: Instant,
}

static JOBS: LazyLock<Mutex<HashMap<String, Record>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(super) struct Job {
    pub(super) activity: Option<Arc<super::Activity>>,
    tracked: Option<(String, Arc<AtomicBool>)>,
}

impl Job {
    pub fn start(value: &Value) -> Result<Self> {
        let Some(id) = parse_id(value)? else {
            return Ok(Self {
                tracked: None,
                activity: None,
            });
        };
        let mut jobs = JOBS.lock().map_err(|_| {
            t("无法创建压缩包任务。", "Could not create the archive task.").to_string()
        })?;
        remove_expired(&mut jobs);
        if jobs.len() >= MAX_JOBS && !jobs.contains_key(id) {
            return Err(t(
                "压缩包任务过多，请稍后重试。",
                "Too many archive tasks are running. Try again later.",
            )
            .into());
        }
        let record = jobs.entry(id.to_owned()).or_insert_with(|| Record {
            flag: Arc::new(AtomicBool::new(false)),
            started: false,
            created: Instant::now(),
        });
        if record.started {
            return Err(t("重复的压缩包任务。", "Duplicate archive task.").into());
        }
        record.started = true;
        let job = Self {
            activity: None,
            tracked: Some((id.to_owned(), Arc::clone(&record.flag))),
        };
        drop(jobs);
        job.check()?;
        Ok(job)
    }

    pub fn check(&self) -> Result<()> {
        self.check_io().map_err(display)
    }

    pub fn check_io(&self) -> io::Result<()> {
        static NEVER: AtomicBool = AtomicBool::new(false);
        let flag = self
            .tracked
            .as_ref()
            .map_or(&NEVER, |(_, flag)| flag.as_ref());
        if flag.load(Ordering::Acquire)
            || self.activity.as_ref().is_some_and(|a| !a.checkpoint(flag))
        {
            // io::copy internally retries Interrupted, so cancellation uses a terminal error.
            return Err(io::Error::other(t(
                "ARCHIVE_CANCELLED: 已取消压缩包操作。",
                "ARCHIVE_CANCELLED: Archive operation cancelled.",
            )));
        }
        Ok(())
    }

    pub fn reader<R: Read>(&self, input: R) -> CheckedRead<'_, R> {
        CheckedRead {
            job: self,
            input,
            count: false,
        }
    }
    pub fn source<R: Read>(&self, input: R) -> CheckedRead<'_, R> {
        CheckedRead {
            job: self,
            input,
            count: true,
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if let Some((id, _)) = &self.tracked {
            if let Ok(mut jobs) = JOBS.lock() {
                jobs.remove(id);
            }
        }
    }
}

pub(super) struct CheckedRead<'a, R> {
    job: &'a Job,
    input: R,
    count: bool,
}

impl<R: Read> Read for CheckedRead<'_, R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.job.check_io()?;
        let n = self.input.read(bytes)?;
        if self.count
            && let Some(a) = &self.job.activity
        {
            a.advance(n);
        }
        Ok(n)
    }
}

impl<R: io::Seek> io::Seek for CheckedRead<'_, R> {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        self.job.check_io()?;
        self.input.seek(pos)
    }
}

pub(super) fn cancel(value: &Value) -> Result<bool> {
    let Some(id) = parse_id(value)? else {
        return Ok(false);
    };
    let mut jobs = JOBS
        .lock()
        .map_err(|_| t("无法取消压缩包任务。", "Could not cancel the archive task.").to_string())?;
    remove_expired(&mut jobs);
    if let Some(record) = jobs.get(id) {
        record.flag.store(true, Ordering::Relaxed);
        return Ok(true);
    }
    // A cancellation may overtake an operation that has not reached a worker yet.
    if jobs.len() < MAX_JOBS {
        jobs.insert(
            id.to_owned(),
            Record {
                flag: Arc::new(AtomicBool::new(true)),
                started: false,
                created: Instant::now(),
            },
        );
    }
    Ok(false)
}

fn parse_id(value: &Value) -> Result<Option<&str>> {
    if value.is_null() {
        return Ok(None);
    }
    value
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 96)
        .map(Some)
        .ok_or_else(|| t("压缩包任务标识无效。", "Invalid archive task ID.").into())
}

fn remove_expired(jobs: &mut HashMap<String, Record>) {
    jobs.retain(|_, entry| entry.started || entry.created.elapsed() < Duration::from_secs(60));
}
