//! FileSkiff-to-FileSkiff transfers are short-lived and initiated by the user.
//! Android transfers are handed to the existing Quicker Link outbox.
mod channel;
mod discovery;
mod phone;
mod transfer;

use crate::{files, i18n::t, strings, text};
use serde::Serialize;
use serde_json::{Value, json};
use std::net::{Shutdown, SocketAddrV4, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, String>;
const MAX_FILES: usize = 128;
const OFFER_TIMEOUT: Duration = Duration::from_secs(90);
const LISTEN_TIMEOUT: Duration = Duration::from_secs(180);

fn expires(timeout: Duration) -> u64 {
    (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        + timeout)
        .as_millis() as u64
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "FileSkiff".into())
}

fn invalid_session() -> String {
    t(
        "传输已变化，请重新打开互传面板。",
        "The transfer changed. Reopen the transfer panel.",
    )
    .into()
}

fn stopped() -> String {
    t("已取消传输。", "Transfer cancelled.").into()
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Progress {
    name: String,
    size: u64,
    done: u64,
    saved: bool,
    saved_name: String,
}

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    id: u64,
    role: &'static str,
    phase: &'static str,
    name: String,
    peer: String,
    folder: String,
    addresses: Vec<String>,
    code: String,
    expires_at: u64,
    message: String,
    files: Vec<Progress>,
}

impl Snapshot {
    fn idle(folder: String) -> Self {
        Self {
            phase: "idle",
            folder,
            name: device_name(),
            ..Default::default()
        }
    }
    fn finished(&self) -> bool {
        matches!(self.phase, "done" | "error" | "cancelled")
    }
}

#[derive(Default)]
struct State {
    view: Snapshot,
    socket: Option<TcpStream>,
    decision: Option<mpsc::Sender<bool>>,
}

#[derive(Default)]
struct Job {
    state: Mutex<State>,
    cancelled: AtomicBool,
}

impl Job {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn check(&self) -> Result<()> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(stopped());
        }
        Ok(())
    }

    fn attach(&self, stream: &TcpStream) -> Result<()> {
        let mut state = self.lock();
        self.check()?;
        state.socket = Some(stream.try_clone().map_err(|e| e.to_string())?);
        Ok(())
    }

    fn cancel(&self) {
        let mut state = self.lock();
        if state.view.finished() {
            return;
        }
        self.cancelled.store(true, Ordering::Release);
        if let Some(stream) = state.socket.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        state.decision.take();
    }

    fn finish(&self, outcome: Result<()>) {
        let mut state = self.lock();
        state.socket.take();
        state.decision.take();
        let view = &mut state.view;
        view.code.clear();
        view.addresses.clear();
        view.expires_at = 0;
        let all_saved = !view.files.is_empty() && view.files.iter().all(|f| f.saved);
        view.message.clear();
        if all_saved || outcome.is_ok() {
            view.phase = "done";
        } else if self.cancelled.load(Ordering::Acquire) {
            view.phase = "cancelled";
            view.message = stopped();
        } else if let Err(error) = outcome {
            view.phase = "error";
            view.message = error;
        }
    }

    fn decision(&self, accept: bool) -> Result<()> {
        let mut state = self.lock();
        self.check()?;
        let decision = state.decision.take().ok_or_else(invalid_session)?;
        decision.send(accept).map_err(|_| invalid_session())
    }

    fn confirm(
        &self,
        channel: &mut channel::Channel,
        peer: String,
        files: Vec<Progress>,
    ) -> Result<bool> {
        let (sender, receiver) = mpsc::channel();
        {
            let mut state = self.lock();
            self.check()?;
            state.decision = Some(sender);
            let view = &mut state.view;
            view.phase = "confirm";
            view.peer = peer;
            view.expires_at = expires(OFFER_TIMEOUT);
            view.files = files;
        }
        let answer = channel.wait_for_decision(receiver, OFFER_TIMEOUT);
        self.check()?;
        answer
    }
}

struct Running {
    job: Arc<Job>,
    worker: JoinHandle<()>,
}

#[derive(Default)]
pub struct Service {
    active: Mutex<Option<Running>>,
    downloads: OnceLock<String>,
    phone_busy: Mutex<()>,
    shutting_down: AtomicBool,
}

impl Service {
    fn idle(&self) -> Snapshot {
        let folder = self.downloads.get_or_init(|| {
            files::locations()
                .into_iter()
                .find(|place| place.kind == "downloads")
                .map(|place| place.path)
                .unwrap_or_default()
        });
        Snapshot::idle(folder.clone())
    }

    pub fn request(&self, args: &Value) -> Result<Value> {
        let action = text(args, "action")?;
        match action {
            "discover" => return discovery::discover(),
            "phone_help" => return phone::help(),
            "phone" | "custom" => {
                let _busy = self.phone_busy.try_lock().map_err(|_| {
                    t(
                        "正在调用手机互传动作。",
                        "A phone action is already running.",
                    )
                })?;
                // Keep the exact shelf selection pinned until Quicker has
                // acknowledged the handoff. Never pass shelf IDs to a device.
                let _sources = phone::hold_outgoing(args)?;
                return if action == "custom" {
                    phone::custom(args)
                } else {
                    phone::draft(strings(args, "paths")?)
                };
            }
            _ => {}
        }
        let mut active = self.active.lock().map_err(|_| invalid_session())?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(stopped());
        }
        if matches!(action, "send" | "receive") {
            if active
                .as_ref()
                .is_some_and(|run| !run.job.lock().view.finished())
            {
                return Err(t("已有传输正在进行。", "A transfer is already in progress.").into());
            }
            static NEXT_ID: AtomicU64 = AtomicU64::new(1);
            let mut view = self.idle();
            view.id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let task = if action == "send" {
                let address = text(args, "address")?
                    .trim()
                    .parse::<SocketAddrV4>()
                    .ok()
                    .filter(|a| a.port() > 0 && (a.ip().is_private() || a.ip().is_loopback()))
                    .ok_or(t(
                        "请填写接收方显示的局域网 IP:端口。",
                        "Enter the receiver's LAN IPv4 address and port.",
                    ))?;
                let code = text(args, "code")?.trim();
                if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(t(
                        "请输入六位数字接收码。",
                        "Enter the six-digit receiving code.",
                    )
                    .into());
                }
                let paths = strings(args, "paths")?;
                if paths.is_empty() || paths.len() > MAX_FILES {
                    return Err(t("每次可发送 1 至 128 个文件。", "Select 1 to 128 files.").into());
                }
                view.role = "send";
                view.phase = "connecting";
                view.peer = address.to_string();
                transfer::Task::Send {
                    sources: crate::shelf::hold(args, &paths)?,
                    paths,
                    address,
                    code: code.to_owned(),
                }
            } else {
                view.role = "receive";
                view.phase = "waiting";
                view.folder = text(args, "folder")?.to_owned();
                let server = transfer::Server::listen(Path::new(&view.folder))?;
                view.folder = crate::clean_path(&server.folder);
                view.addresses = server.addresses();
                view.code = server.code.clone();
                view.expires_at = expires(LISTEN_TIMEOUT);
                transfer::Task::Receive(server)
            };
            let job = Arc::new(Job::default());
            job.lock().view = view;
            let worker_job = Arc::clone(&job);
            let worker = thread::Builder::new()
                .name("fileskiff-lan".into())
                .spawn(move || {
                    let outcome = task.run(&worker_job);
                    worker_job.finish(outcome);
                })
                .map_err(|e| e.to_string())?;
            *active = Some(Running { job, worker });
        } else if action != "status" {
            let run = active.as_ref().ok_or_else(invalid_session)?;
            if args["id"].as_u64() != Some(run.job.lock().view.id) {
                return Err(invalid_session());
            }
            match action {
                "cancel" => run.job.cancel(),
                "accept" | "reject" => run.job.decision(action == "accept")?,
                "reset" if run.job.lock().view.finished() => {
                    active.take();
                }
                _ => return Err(invalid_session()),
            }
        }
        Ok(match active.as_ref() {
            Some(run) => json!(run.job.lock().view),
            None => json!(self.idle()),
        })
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.try_lock().map_or(true, |active| {
            active
                .as_ref()
                .is_some_and(|run| !run.job.lock().view.finished())
        })
    }

    pub fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(run) = active.take() {
            run.job.cancel();
            let _ = run.worker.join();
        }
    }
}
