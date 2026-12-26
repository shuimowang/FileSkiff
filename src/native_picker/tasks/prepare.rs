//! Prepare an operation while another job owns the queue. Only the read-only
//! phase uses the background executor. The actual file operation stays on the
//! task thread, and cancelled/failed inspections can never start it.
use super::{Operation, identity};
use crate::i18n::t;
use async_channel::{Receiver, bounded};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Check {
    result: Receiver<Result<(), String>>,
    active: AtomicBool,
    cancelled: AtomicBool,
}
impl Check {
    fn wait(&self) -> Result<(), String> {
        let ready = self.result.recv_blocking();
        self.active.store(false, Ordering::Release);
        if self.cancelled.load(Ordering::Acquire) {
            return Err(t("已取消", "Cancelled").into());
        }
        ready.map_err(|_| {
            t("文件任务意外中断。", "File task interrupted unexpectedly.").to_owned()
        })?
    }
    pub(super) fn active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        // Wakes the task even when a filesystem driver hasn't returned from
        // a metadata call. The read side checks for closure between items.
        self.result.close();
    }
}

pub(super) fn prepare(
    paths: Arc<[String]>,
    destination: String,
    operation: Operation,
) -> (
    Arc<Check>,
    Operation,
    impl Future<Output = ()> + Send + 'static,
) {
    let (begin, turn) = bounded(1);
    let (done, result) = bounded(1);
    let check = Arc::new(Check {
        result,
        active: AtomicBool::new(true),
        cancelled: AtomicBool::new(false),
    });
    let reader = async move {
        let stopped = || done.is_closed();
        let status = match identity::Snapshot::capture(paths, &destination, stopped) {
            Ok(snapshot) => {
                // Holding a future while queued consumes no worker thread.
                if turn.recv().await.is_err() || stopped() {
                    return;
                }
                snapshot.verify(stopped)
            }
            Err(msg) => Err(msg),
        };
        let _ = done.try_send(status);
    };
    let running = check.clone();
    let call: Operation = Box::new(move || {
        let _ = begin.try_send(());
        running.wait()?;
        operation()
    });
    (check, call, reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::mpsc,
        task::{Context, Wake, Waker},
        thread,
        time::Duration,
    };
    struct Signal(mpsc::SyncSender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.try_send(());
        }
    }

    fn sample() -> (tempfile::TempDir, Arc<[String]>, String) {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("input.txt");
        let dest = dir.path().join("selected");
        fs::create_dir(&dest).unwrap();
        fs::write(&source, "first").unwrap();
        let paths = vec![source.to_str().unwrap().to_owned()].into();
        (dir, paths, dest.to_str().unwrap().to_owned())
    }
    #[test]
    fn cancelled_while_the_reader_is_stalled_does_not_wait_for_io_or_run_the_action() {
        let (_dir, paths, dest) = sample();
        let (job, call, reader) = prepare(paths, dest, Box::new(|| panic!("unexpected operation")));
        let (done, reply) = mpsc::channel();
        let worker = thread::spawn(move || done.send(call()).unwrap());
        // The capture future has not been scheduled. Cancellation must release
        // the file thread without waiting for a file system or a timer.
        job.cancel();
        assert!(reply.recv_timeout(Duration::from_secs(2)).unwrap().is_err());
        worker.join().unwrap();
        assert!(!job.active());
        assert!(
            std::pin::pin!(reader)
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_ready()
        );
    }
    #[test]
    fn dropped_reader_fails_closed() {
        let (_dir, paths, dest) = sample();
        let (_, call, reader) = prepare(paths, dest, Box::new(|| panic!("unexpected operation")));
        drop(reader);
        assert!(call().is_err());
    }
    #[test]
    fn verified_job_shares_sources_and_rejects_replacement_before_publishing() {
        for changed in [true, false] {
            let (dir, paths, dest) = sample();
            let output = dir.path().join("selected").join("out.txt");
            let copy = output.clone();
            let operation_paths = paths.clone();
            let (_job, call, check) = prepare(
                paths.clone(),
                dest,
                Box::new(move || {
                    fs::copy(&operation_paths[0], &copy).unwrap();
                    Ok((vec![copy.to_string_lossy().to_string()], String::new()))
                }),
            );
            let (tx, woken) = mpsc::sync_channel(1);
            let waker = Waker::from(Arc::new(Signal(tx)));
            let mut cx = Context::from_waker(&waker);
            let mut reader = std::pin::pin!(check);
            assert!(reader.as_mut().poll(&mut cx).is_pending());
            assert!(Arc::strong_count(&paths) >= 3);
            if changed {
                fs::rename(&paths[0], dir.path().join("move-aside.txt")).unwrap();
                fs::write(&paths[0], "other").unwrap();
            }
            let worker = thread::spawn(call);
            woken.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(reader.as_mut().poll(&mut cx).is_ready());
            assert_eq!(worker.join().unwrap().is_ok(), !changed);
            assert_eq!(output.exists(), !changed);
            if !changed {
                assert_eq!(fs::read(&output).unwrap(), b"first");
            }
        }
    }
    #[test]
    fn cancelled_after_verified_result_never_starts_operation() {
        let (tx, rx) = bounded(1);
        let check = Check {
            result: rx,
            active: AtomicBool::new(true),
            cancelled: AtomicBool::new(false),
        };
        tx.try_send(Ok(())).unwrap();
        check.cancel();
        assert!(check.wait().is_err());
        assert!(!check.active());
    }
}
