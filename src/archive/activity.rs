//! Progress for a single native create/extract operation. Only reads of
//! source members and writes of extracted bytes count; indexing the input
//! archive and password verification must not double count those bytes.
use serde_json::{Value, json};
use std::sync::{
    Condvar, Mutex,
    atomic::{AtomicU64, Ordering},
};

#[derive(Default)]
struct State {
    paused: bool,
    cancelled: bool,
    published: usize,
    name: String,
    position: usize,
    count: usize,
    bytes: u64,
    groups: usize,
}
#[derive(Default)]
pub(crate) struct Activity {
    state: Mutex<State>,
    changed: Condvar,
    done: AtomicU64,
    group: AtomicU64,
}
impl Activity {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancelled
    }
    pub(crate) fn pause(&self, value: bool) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.cancelled {
            state.paused = value;
        }
        self.changed.notify_all();
    }
    pub(crate) fn cancel(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.cancelled = true;
        state.paused = false;
        self.changed.notify_all();
    }
    pub(super) fn checkpoint(&self, external: &std::sync::atomic::AtomicBool) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        while state.paused && !state.cancelled && !external.load(Ordering::Acquire) {
            state = self
                .changed
                .wait_timeout(state, std::time::Duration::from_millis(250))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        !state.cancelled && !external.load(Ordering::Acquire)
    }
    pub(super) fn plan(&self, groups: usize, count: usize, bytes: u64) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.groups = groups;
        s.count = count;
        s.position = 0;
        s.bytes = bytes;
        self.group.store(0, Ordering::Release);
    }
    pub(super) fn entry(&self, name: &str) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.position += 1;
        name.clone_into(&mut s.name);
    }
    pub(super) fn advance(&self, n: usize) {
        self.done.fetch_add(n as u64, Ordering::Relaxed);
        self.group.fetch_add(n as u64, Ordering::Relaxed);
    }
    pub(super) fn publish(&self) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .published += 1;
    }
    pub(crate) fn status(&self) -> Value {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        json!({
            "cancelled":s.cancelled,"paused":s.paused,"canCancel":true,"canPause":true,
            "name":s.name,"copied":self.done.load(Ordering::Relaxed),"position":s.position,
            "count":s.count,"groups":s.groups,"published":s.published,"groupTotal":s.bytes,
            "groupDone":self.group.load(Ordering::Relaxed),"total":if s.groups==1{s.bytes}else{0}
        })
    }
}
#[cfg(test)]
mod tests {
    use super::Activity;
    use std::sync::{Arc, atomic::AtomicBool};
    #[test]
    fn activity_is_local_and_cancel_wakes_a_paused_decoder() {
        let a = Arc::new(Activity::default());
        a.plan(2, 3, 50);
        a.entry("甲.txt");
        a.advance(50);
        a.publish();
        a.plan(2, 1, 10);
        a.entry("乙.txt");
        a.advance(2);
        let snapshot = a.status();
        assert_eq!(snapshot["copied"], 52);
        assert_eq!(snapshot["published"], 1);
        assert_eq!(snapshot["groupDone"], 2);
        a.pause(true);
        let other = a.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let handle =
            std::thread::spawn(move || tx.send(other.checkpoint(&AtomicBool::new(false))).unwrap());
        assert!(
            rx.recv_timeout(std::time::Duration::from_millis(50))
                .is_err()
        );
        a.cancel();
        assert!(!rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap());
        handle.join().unwrap();
        assert!(Activity::default().checkpoint(&AtomicBool::new(false)));
    }
}
