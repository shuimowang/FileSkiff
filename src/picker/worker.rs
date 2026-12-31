//! Request-local state for supervised dialogs. Never put the caller, save
//! suggestions or selection in reusable process-wide environment variables.
use super::{Pairing, Picker, wire};
use serde_json::{Value, json};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

pub(crate) struct Inbox {
    pub resident: u32,
    pub requests: async_channel::Receiver<wire::Command>,
}

#[derive(Debug)]
pub(crate) struct Round {
    id: u64,
    resident: u32,
    pub pairing: Pairing,
    pub app: String,
    pub directory_upload: bool,
    pub clear: AtomicBool,
    finished: AtomicBool,
    listing_reported: AtomicBool,
    tx: async_channel::Sender<wire::Reply>,
}

impl Round {
    pub(crate) fn new(
        resident: u32,
        request: &wire::Request,
    ) -> (Arc<Self>, async_channel::Receiver<wire::Reply>) {
        let (tx, rx) = async_channel::bounded(1);
        let round = Self {
            id: request.id,
            resident,
            pairing: Pairing::new(request.origin.clone()),
            app: request.app.clone(),
            directory_upload: request.directory_upload,
            clear: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            listing_reported: AtomicBool::new(false),
            tx,
        };
        (Arc::new(round), rx)
    }
    pub(crate) fn busy(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }
    pub(crate) fn complete(&self, code: i32, mut body: Value) {
        if self.finished.swap(true, Ordering::AcqRel) {
            return;
        }
        if self.clear.load(Ordering::Acquire) {
            body["clearSavePlaces"] = true.into();
        }
        let _ = self.tx.try_send(wire::Reply {
            id: self.id,
            code,
            body,
        });
    }
    pub(crate) fn fallback(&self) {
        self.complete(
            3,
            json!({"ok":false,"cancelled":false,"error":"use_system_dialog","paths":[]}),
        );
    }
    /// Only this window can return focus. The resident owns the last check
    /// and applies a choice at most once after our window is closed.
    pub(crate) async fn handoff(
        self: &Arc<Self>,
        reply: &mut wire::Reply,
        cx: &mut gpui::AsyncApp,
    ) {
        if reply.code == 1 {
            let round = self.clone();
            let dismissed = cx
                .background_executor()
                .spawn(async move { round.pairing.dismiss(Some(round.resident)) })
                .await;
            if dismissed {
                reply.body["nativeCancelSent"] = true.into();
                return;
            }
        }
        self.pairing.return_focus(Some(self.resident));
    }
}

pub(crate) fn connect() -> io::Result<Inbox> {
    super::prevent_inheritance();
    let resident = crate::automation::trusted_host_pid().ok_or(io::ErrorKind::PermissionDenied)?;
    let (send, requests) = async_channel::bounded(2);
    thread::Builder::new()
        .name("picker-supervisor".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            let mut last = None;
            let mut seq = 0u64;
            while let Ok(command) = wire::receive::<wire::Command>(&mut input) {
                if !crate::window_context::peer(resident) {
                    break;
                }
                match &command {
                    wire::Command::Prepare { owner } if *owner == 0 => break,
                    wire::Command::Prepare { .. } => {}
                    wire::Command::Show(request) => {
                        if request.id <= seq
                            || request.args.len() > 1024
                            || request.places.len() > 3
                        {
                            break;
                        }
                        seq = request.id;
                        last = Some(request.origin.clone());
                    }
                }
                if send.try_send(command).is_err() {
                    break;
                }
            }
            // The binding closed, the resident died, or the channel broke.
            // Check the exact ownership property before restoring any veil.
            crate::background::restore_on_disconnect(last.as_deref());
            std::process::exit(0);
        })?;
    Ok(Inbox { resident, requests })
}

impl Picker {
    pub(crate) fn first_listing(&self) -> bool {
        self.round
            .as_ref()
            .is_some_and(|r| !r.listing_reported.swap(true, Ordering::Relaxed))
    }
    pub(crate) fn closing(&self) -> bool {
        self.round
            .as_ref()
            .map_or_else(super::dismissing, |r| r.busy())
    }
    pub(crate) fn close_request(&self) {
        if let Some(r) = &self.round {
            r.complete(
                1,
                json!({"ok":false,"cancelled":true,"error":"cancelled","paths":[]}),
            );
        } else {
            super::request_cancel();
        }
    }
    pub(crate) fn choose(&self, paths: &Value) {
        if let Some(r) = &self.round {
            r.complete(0, json!({"ok":true,"cancelled":false,"paths":paths}));
        } else {
            super::finish(paths)
        }
    }
    pub(crate) fn return_to_system(&self) {
        if let Some(r) = &self.round {
            r.fallback()
        } else {
            super::return_native()
        }
    }
    pub(crate) fn continue_here(&self, folder: &str, name: Option<&str>) {
        if let Some(r) = &self.round {
            r.complete(
                3,
                json!({"ok":false,"cancelled":false,"error":"continue_in_system_dialog",
                    "paths":[],"folder":folder,"name":name}),
            );
        } else {
            super::continue_native(folder, name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_round_cannot_finish_again_or_pollute_the_next_request() {
        let mut req = wire::Request {
            id: 1,
            app: "chrome.exe".into(),
            origin: "77:a".into(),
            directory_upload: false,
            args: vec![],
            places: vec![],
        };
        let (first, rx1) = Round::new(42, &req);
        first.clear.store(true, Ordering::Release);
        first.fallback();
        let reply = rx1.try_recv().unwrap();
        assert!(reply.body["clearSavePlaces"] == true && reply.code == 3);
        req.id = 2;
        req.origin = "11:b".into();
        req.app = "msedge.exe".into();
        let (next, rx2) = Round::new(42, &req);
        first.complete(0, json!({"ok":true}));
        assert!(rx1.try_recv().is_err() && rx2.try_recv().is_err());
        assert!(!next.busy() && !next.clear.load(Ordering::Acquire));
        assert_eq!(next.pairing.origin, "11:b");
        next.complete(1, json!({"ok":false,"cancelled":true}));
        let reply = rx2.try_recv().unwrap();
        assert_eq!(reply.id, 2);
        assert!(reply.body.get("clearSavePlaces").is_none());
    }
}
