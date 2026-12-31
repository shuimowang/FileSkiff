//! A single parent-owned worker for one dialog binding. No GPU work at
//! sign-in. The first matching native dialog starts the renderer in parallel
//! with Shell initialization; requests never share a window or a reply.
use super::*;
use crate::picker::wire;
use std::{
    io,
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const SPECULATIVE: Duration = Duration::from_secs(4);
const MIB: u64 = 1024 * 1024;
const OCCASIONAL: Duration = Duration::from_secs(12);
const BURST: Duration = Duration::from_secs(25);

fn pressure() -> bool {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        GlobalMemoryStatusEx(&mut status) != 0
            && (status.dwMemoryLoad >= 90 || status.ullAvailPhys < 512 * MIB)
    }
}
fn keep_for(uses: u64, bytes: Option<u64>, low: bool) -> Duration {
    if low || uses >= MAX_USES || bytes.is_some_and(|n| n >= 96 * MIB) {
        Duration::ZERO
    } else if bytes.is_none_or(|n| n > 64 * MIB) || uses == 0 {
        SPECULATIVE
    } else if uses == 1 {
        OCCASIONAL
    } else {
        BURST
    }
}
const MAX_USES: u64 = 24;
const DRAIN: Duration = Duration::from_millis(1000);

type Job = Box<dyn FnOnce(Option<&mut Worker>) + Send>;
enum Work {
    Warm,
    Prepare(isize),
    Open(Job),
}

pub(super) struct Pool {
    host: isize,
    tx: Option<mpsc::SyncSender<Work>>,
}

impl Pool {
    pub fn new(host: isize) -> Self {
        Self { tx: None, host }
    }
    fn queue(&mut self, mut item: Work) -> bool {
        if let Some(queue) = &self.tx {
            match queue.try_send(item) {
                Ok(()) => return true,
                Err(mpsc::TrySendError::Full(_)) => return false,
                Err(mpsc::TrySendError::Disconnected(v)) => item = v,
            }
        }
        let (tx, rx) = mpsc::sync_channel(3);
        let host = self.host;
        if tx.try_send(item).is_err()
            || thread::Builder::new()
                .name("picker-broker".into())
                .spawn(move || serve(rx, host))
                .is_err()
        {
            return false;
        }
        self.tx = Some(tx);
        true
    }
    pub fn prime(&mut self, owner: isize) {
        self.queue(Work::Prepare(owner));
    }
    pub fn warm(&mut self) {
        self.queue(Work::Warm);
    }
    pub fn run(&mut self, job: impl FnOnce(Option<&mut Worker>) + Send + 'static) -> bool {
        self.queue(Work::Open(Box::new(job)))
    }
}

fn serve(rx: mpsc::Receiver<Work>, host: isize) {
    let mut worker: Option<Worker> = None;
    let mut timeout = SPECULATIVE;
    loop {
        let request = if worker.is_some() {
            match rx.recv_timeout(timeout) {
                Ok(v) => v,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    worker = None;
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            let Ok(v) = rx.recv() else { break };
            v
        };
        if worker.as_mut().is_some_and(|w| !w.live()) {
            worker = None;
        }
        if !matches!(request, Work::Open(_)) && pressure() {
            worker = None;
            continue;
        }
        if worker.is_none() {
            worker = Worker::spawn(host).ok();
            timeout = SPECULATIVE;
        }
        if let Work::Prepare(owner) = request {
            // A non-file modal can also disable its owner. Drop any unused
            // surface promptly, including when the last use was a burst.
            timeout = SPECULATIVE;
            if let Some(w) = &mut worker
                && !w.prime(owner)
            {
                worker = None;
            }
        }
        if let Work::Open(job) = request {
            job(worker.as_mut());
            timeout = worker
                .as_ref()
                .filter(|w| !w.tainted)
                .map_or(Duration::ZERO, |w| {
                    keep_for(
                        w.serial,
                        crate::module_status::private_bytes(w.id()),
                        pressure(),
                    )
                });
            if timeout.is_zero() {
                worker = None;
            }
        }
    }
}

enum Event {
    Reply(wire::Reply),
    Released(u64),
    Lost,
}

// An unexpected return to Windows must not leave an invisible, unowned
// child. Wake the broker even if the child has stopped pumping UI events.
pub(super) struct Interest {
    // Closing the worker at the usage/memory limit is not a supervisor
    // crash. Keep the writer alive until the resident drops its veil.
    _connection: Arc<Connection>,
    sequence: u64,
    events: mpsc::Sender<Event>,
}
impl Drop for Interest {
    fn drop(&mut self) {
        let _ = self.events.send(Event::Released(self.sequence));
    }
}

// Closing the last stdin writer disconnects the private worker. Its
// independent lifetime thread handles EOF even during a slow provider call.
struct Connection {
    input: io::PipeWriter,
    _registration: crate::module_status::PickerRegistration,
}
impl Connection {
    fn claim(self: &Arc<Self>, sequence: u64, events: &mpsc::Sender<Event>) -> Interest {
        Interest {
            _connection: self.clone(),
            sequence,
            events: events.clone(),
        }
    }
}

pub(super) struct Worker {
    process: Child,
    connection: Arc<Connection>,
    events: mpsc::Sender<Event>,
    receive: mpsc::Receiver<Event>,
    serial: u64,
    tainted: bool,
}
impl Worker {
    fn spawn(host: isize) -> io::Result<Self> {
        let (reader, input) = io::pipe()?;
        let mut process = Command::new(env::current_exe()?)
            .arg("--picker-worker")
            .env_remove("FILESKIFF_DIALOG_ORIGIN")
            .env_remove("FILESKIFF_DIALOG_DIRECT")
            .env_remove("FILESKIFF_DIALOG_RETURN")
            .env_remove("FILESKIFF_DIALOG_DIRECTORY_UPLOAD")
            .env_remove("FILESKIFF_DIALOG_APP")
            .env_remove("FILESKIFF_DIALOG_SAVE_PLACES")
            .stdin(Stdio::from(reader))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        let mut out = process.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        let (events, receive) = mpsc::channel();
        let send = events.clone();
        thread::Builder::new()
            .name("picker-responses".into())
            .spawn(move || {
                while let Ok(reply) = wire::receive(&mut out) {
                    if send.send(Event::Reply(reply)).is_err() {
                        return;
                    }
                }
                let _ = send.send(Event::Lost);
            })?;
        Ok(Self {
            connection: Arc::new(Connection {
                input,
                _registration: crate::module_status::PickerRegistration::attach(host, process.id()),
            }),
            process,
            events,
            receive,
            serial: 0,
            tainted: false,
        })
    }

    fn live(&mut self) -> bool {
        matches!(self.process.try_wait(), Ok(None))
    }
    pub fn id(&self) -> u32 {
        self.process.id()
    }
    pub fn claim(&mut self) -> Interest {
        self.serial += 1;
        self.connection.claim(self.serial, &self.events)
    }

    fn prime(&mut self, owner: isize) -> bool {
        wire::send(&self.connection.input, &wire::Command::Prepare { owner }).is_ok()
    }
    pub fn exchange(&mut self, mut request: wire::Request) -> Option<wire::Reply> {
        self.tainted = true;
        request.id = self.serial;
        wire::send(&self.connection.input, &wire::Command::Show(request)).ok()?;
        let mut until: Option<Instant> = None;
        loop {
            let event = match until {
                Some(t) => self
                    .receive
                    .recv_timeout(t.saturating_duration_since(Instant::now()))
                    .ok()?,
                None => self.receive.recv().ok()?,
            };
            match event {
                // A native cancellation may destroy the host just before
                // its owner is enabled. Drain *only* this reply, bounded.
                Event::Released(s) if s == self.serial => {
                    until = Some(Instant::now() + DRAIN);
                }
                Event::Released(_) => continue,
                Event::Reply(reply) if reply.id == self.serial => {
                    self.tainted = false;
                    return Some(reply);
                }
                Event::Lost | Event::Reply(_) => return None,
            }
        }
    }
}

// Exercise the actual pipe and owner property, on disposable common
// dialogs only. Simulate both the old EOF order and a normal retirement.
#[cfg(test)]
pub(super) fn verify_retirement(before: &Snapshot) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    let target = before.target;
    let token = marker(before);
    let pid = std::process::id();
    for hold in [false, true] {
        let guard = veil::Guard::begin(target.identity()).expect("private window");
        let (reader, input) = io::pipe().unwrap();
        let connection = Arc::new(Connection {
            input,
            _registration: crate::module_status::PickerRegistration::attach(0, pid),
        });
        let (tx, rx) = mpsc::channel();
        let ticket = hold.then(|| connection.claim(MAX_USES, &tx));
        let pair = (guard, ticket);
        assert!(keep_for(MAX_USES, Some(40 * MIB), false).is_zero());
        drop(connection);
        let alive = || unsafe {
            PeekNamedPipe(
                reader.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
            ) != 0
        };
        assert_eq!(alive(), hold);
        if !alive() {
            veil::restore_on_disconnect(Some(&token));
        }
        // Check the real mask on an actual Windows file dialog.
        assert_eq!(veil::waiting(target.window()), hold);
        drop(pair);
        assert!(!alive());
        assert!(!veil::waiting(target.window()));
        if hold {
            assert!(matches!(rx.try_recv(), Ok(Event::Released(MAX_USES))));
        }
    }
    eprintln!("Retirement: old EOF exposed native dialog; new pipe stayed open through handoff");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trusted_pipe_survives_24_requests_and_retires_with_last_lease() {
        use std::io::{BufRead, BufReader};
        const PARENT: &str = "FILESKIFF_TEST_WORKER_PARENT";
        if let Ok(value) = env::var(PARENT) {
            let inbox = crate::picker::worker::connect().unwrap();
            assert_eq!(inbox.resident, value.parse::<u32>().unwrap());
            for expected in 1..=MAX_USES {
                assert!(matches!(
                    inbox.requests.recv_blocking().unwrap(),
                    wire::Command::Prepare { owner: 42 }
                ));
                let wire::Command::Show(req) = inbox.requests.recv_blocking().unwrap() else {
                    panic!()
                };
                assert_eq!(req.id, expected);
                println!("accepted {expected}");
            }
            // Only EOF from the last retained writer may end this worker.
            thread::sleep(Duration::from_secs(6));
            panic!("lifetime pipe did not terminate");
        }
        let (reader, input) = io::pipe().unwrap();
        let mut child = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                concat!(
                    module_path!(),
                    "::trusted_pipe_survives_24_requests_and_retires_with_last_lease"
                )
                .split_once("::")
                .unwrap()
                .1,
                "--nocapture",
                "--test-threads=1",
            ])
            .env(PARENT, std::process::id().to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::from(reader))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let out = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        let join = thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some((_, num)) = line.rsplit_once("accepted ") {
                    let _ = tx.send(num.parse::<u64>().unwrap());
                }
            }
        });
        let link = Arc::new(Connection {
            input,
            _registration: crate::module_status::PickerRegistration::attach(0, child.id()),
        });
        let (events, received) = mpsc::channel();
        let mut last = None;
        for id in 1..=MAX_USES {
            let lease = link.claim(id, &events);
            wire::send(&link.input, &wire::Command::Prepare { owner: 42 }).unwrap();
            wire::send(
                &link.input,
                &wire::Command::Show(wire::Request {
                    id,
                    origin: "0:no-window".into(),
                    app: "test.exe".into(),
                    directory_upload: false,
                    args: vec!["--pick-file".into()],
                    places: Vec::new(),
                }),
            )
            .unwrap();
            assert_eq!(rx.recv_timeout(Duration::from_secs(4)).unwrap(), id);
            if id == MAX_USES {
                last = Some(lease);
            } else {
                drop(lease);
                assert!(matches!(received.try_recv(),Ok(Event::Released(n)) if n==id));
            }
        }
        let weak = Arc::downgrade(&link);
        drop(link);
        assert_eq!(weak.strong_count(), 1);
        assert!(child.try_wait().unwrap().is_none());
        drop(last);
        assert_eq!(weak.strong_count(), 0);
        assert!(matches!(received.try_recv(), Ok(Event::Released(MAX_USES))));
        let result = child.wait_with_output().unwrap();
        join.join().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[test]
    fn idle_budget_is_short_and_never_overrides_memory_pressure() {
        assert_eq!(keep_for(0, Some(30 * MIB), false), SPECULATIVE);
        assert_eq!(keep_for(1, Some(40 * MIB), false), OCCASIONAL);
        assert_eq!(keep_for(2, Some(40 * MIB), false), BURST);
        assert_eq!(keep_for(2, None, false), SPECULATIVE);
        assert_eq!(keep_for(3, Some(86 * MIB), false), SPECULATIVE);
        assert!(keep_for(2, Some(96 * MIB), false).is_zero());
        assert!(keep_for(2, Some(10 * MIB), true).is_zero());
        assert!(keep_for(MAX_USES, Some(10 * MIB), false).is_zero());
    }
}
