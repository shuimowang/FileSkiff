//! Per-window, local-only request pipes. There is no broker or on-disk queue.
//! stdin/stdout are private framing for cold starts, never inherited from the
//! calling terminal by the long-lived desktop process.
use super::{windows::Window, *};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawHandle, OwnedHandle},
    },
    ptr::null_mut,
    sync::{Condvar, Mutex},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GetLastError, WAIT_ABANDONED, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FlushFileBuffers,
        PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeServerProcessId, PIPE_REJECT_REMOTE_CLIENTS, WaitNamedPipeW,
        },
        Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
    },
    UI::WindowsAndMessaging::AllowSetForegroundWindow,
};
const REPLY_LIMIT: usize = 16 * 1024 * 1024;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn pipe_name(w: Window) -> String {
    format!(
        r"\\.\pipe\FileSkiff.Nav.1.{}.{:x}.{:x}",
        w.pid, w.hwnd, w.nonce
    )
}
pub(crate) fn write(output: &mut impl Write, body: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(body)?;
    bytes.push(b'\n');
    output.write_all(&bytes)?;
    output.flush()
}
pub(crate) fn read<T: serde::de::DeserializeOwned>(
    input: &mut impl BufRead,
    limit: usize,
) -> io::Result<T> {
    let mut bytes = Vec::new();
    input.take(limit as u64 + 1).read_until(b'\n', &mut bytes)?;
    if bytes.pop() != Some(b'\n') || bytes.len() > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(Into::into)
}
pub(crate) fn startup() -> Result<Incoming> {
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
        System::Console::{GetStdHandle, STD_INPUT_HANDLE},
    };
    if unsafe { GetFileType(GetStdHandle(STD_INPUT_HANDLE)) } != FILE_TYPE_PIPE {
        return Err(Failure::invalid("Private host channel required."));
    }
    let req: Incoming = read(&mut io::stdin().lock(), LIMIT).map_err(Failure::failed)?;
    if !valid(&req) || req.targets.is_empty() {
        return Err(Failure::invalid("Invalid startup request."));
    }
    Ok(req)
}
fn valid_bin_launch(req: &Incoming) -> bool {
    !req.background
        && !req.wait
        && req.maximized
        && !req.split
        && !req.new_tab
        && req.tab.is_none()
        && req.pane.is_none()
        && req.targets.len() == 1
        && !req.targets[0].preview
}

fn valid(req: &Incoming) -> bool {
    if req.recycle_bin
        && (!valid_bin_launch(req)
            || !req.targets[0].selection.is_empty()
            || !req.targets[0].hidden.is_empty())
    {
        return false;
    }
    req.valid_shell_action()
        && id_valid(&req.request_id)
        && req.token.len() == 32
        && req.token.bytes().all(|b| b.is_ascii_hexdigit())
        && req.targets.len() <= 24
        && req
            .targets
            .iter()
            .all(|t| Path::new(&t.folder).is_absolute() && t.selection.len() <= 20000)
        && (!req.split || req.targets.len() == 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_recycle_bin_has_one_unselected_backing_folder() {
        let legacy = json!({
            "token": "0123456789abcdef0123456789abcdef", "requestId": "open",
            "targets": [Target { folder:r"C:\Desktop".into(), ..Default::default() }],
            "roots": [], "newTab": false, "split": false,
            "background": false, "maximized": true, "wait": false
        });
        let mut req: Incoming = serde_json::from_value(legacy).unwrap();
        assert!(valid(&req) && !req.recycle_bin);
        req.recycle_bin = true;
        assert!(valid(&req));
        assert_eq!(serde_json::to_value(&req).unwrap()["recycleBin"], true);
        req.background = true;
        assert!(!valid(&req));
        req.background = false;
        req.targets[0]
            .selection
            .push(r"C:\Desktop\sample.txt".into());
        assert!(!valid(&req));
        req.targets.clear();
        assert!(!valid(&req));
    }
}

fn frame(token: &str, mut result: Value) -> Value {
    result["token"] = json!(token);
    result
}
fn response(input: &mut impl BufRead, token: &str) -> Result<Value> {
    let mut reply: Value = read(input, REPLY_LIMIT).map_err(Failure::failed)?;
    if reply["token"].take() != token || !reply["ok"].is_boolean() {
        return Err(Failure::failed("Invalid response identity."));
    }
    reply.as_object_mut().unwrap().remove("token");
    Ok(reply)
}

// A short session-local mutex serializes client routing, including cold
// starts. It is never held by the UI. Its owner exits on deadline or crash.
struct RouteLock(OwnedHandle);
impl RouteLock {
    fn take(budget: &Budget) -> Result<Self> {
        use std::os::windows::io::FromRawHandle;
        let name = wide(&format!(
            r"Local\FileSkiff.Route.1.{:x}.{}",
            windows::profile(),
            crate::scope_key(&[env::current_exe()
                .map_err(Failure::failed)?
                .to_string_lossy()
                .into_owned()])
        ));
        let raw = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
        if raw.is_null() {
            return Err(Failure::denied());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        match unsafe { WaitForSingleObject(raw, budget.remaining()?.as_millis() as u32) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(handle)),
            WAIT_TIMEOUT => Err(Failure::timeout()),
            _ => Err(Failure::failed(io::Error::last_os_error())),
        }
    }
}
impl Drop for RouteLock {
    fn drop(&mut self) {
        unsafe {
            ReleaseMutex(self.0.as_raw_handle());
        }
    }
}

pub(super) fn send(
    req: Incoming,
    hwnd: Option<isize>,
    mode: Mode,
    json_mode: bool,
    budget: &Budget,
) -> Result<Value> {
    let routing = if mode != Mode::NewWindow && hwnd.is_none() {
        Some(RouteLock::take(budget)?)
    } else {
        None
    };
    if mode != Mode::NewWindow
        && let Some(target) = windows::choose(&req, hwnd)?
    {
        // Each window has its own queue. A slow preview in one must not
        // hold up an independent request to another.
        drop(routing);
        return existing(target, &req, budget);
    }
    let exe = env::current_exe().map_err(Failure::failed)?;
    let (pid, mut input, output) = spawn_host(&exe, budget)?;
    if !req.background {
        unsafe {
            AllowSetForegroundWindow(pid);
        }
    }
    write(&mut input, &req).map_err(Failure::failed)?;
    drop(input);
    if !json_mode && !req.wait && mode == Mode::NewWindow {
        // Plain launch: validated paths and a successful write suffice. Reuse
        // waits for registration so a racing caller cannot spawn a duplicate.
        return Ok(json!({"ok":true,"status":"accepted"}));
    }
    let mut stream = BufReader::new(output);
    let ack = response(&mut stream, &req.token)?;
    drop(routing);
    if ack["ok"] != true || !req.wait {
        return Ok(ack);
    }
    response(&mut stream, &req.token)
}
fn existing(target: Window, req: &Incoming, budget: &Budget) -> Result<Value> {
    let name = pipe_name(target);
    let mut pipe = loop {
        let time = budget.remaining()?;
        match OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
            .open(&name)
        {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                if unsafe { WaitNamedPipeW(wide(&name).as_ptr(), time.as_millis().max(1) as u32) }
                    == 0
                {
                    budget.remaining()?;
                    return Err(Failure::busy());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Err(Failure::denied()),
            Err(_) => {
                return Err(if target.alive() {
                    Failure::busy()
                } else {
                    Failure::gone()
                });
            }
        }
    };
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0
        || pid != target.pid
        || !target.alive()
    {
        return Err(Failure::gone());
    }
    if !req.background {
        unsafe {
            AllowSetForegroundWindow(pid);
        }
    }
    budget.commit()?;
    write(&mut pipe, &req).map_err(Failure::failed)?;
    response(&mut BufReader::new(pipe), &req.token)
}
fn instance(w: Window) -> Result<File> {
    private_pipe(&pipe_name(w))
}
pub(crate) fn private_pipe(endpoint: &str) -> Result<File> {
    let name = wide(endpoint);
    let mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE;
    window_context::private_object(FILE_GENERIC_READ | FILE_GENERIC_WRITE, |attrs| unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            mode,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            65536,
            65536,
            5000,
            attrs,
        )
    })
    .map(File::from)
    .map_err(Failure::failed)
}
fn accepted(hwnd: isize, reused: bool) -> Value {
    let mut value =
        json!({"ok":true,"status":"accepted","ready":false,"reused":reused,"safeToRetry":false});
    windows::decorate(&mut value, hwnd, std::process::id());
    value
}
type Callback = mpsc::Sender<Value>;
pub(crate) struct Host {
    hwnd: isize,
    initial: Mutex<Option<Incoming>>,
    reply: Mutex<HashMap<String, Callback>>,
    ready: Mutex<bool>,
    wake: Condvar,
}
impl Host {
    pub fn attach(
        hwnd: isize,
        roots: &[String],
        initial: Option<Incoming>,
        proxy: async_channel::Sender<Incoming>,
        navigation: bool,
    ) -> Arc<Self> {
        let service = Arc::new(Self {
            hwnd,
            initial: Mutex::new(initial),
            reply: Default::default(),
            ready: Mutex::new(false),
            wake: Condvar::new(),
        });
        if !navigation {
            return service;
        }
        service.register(roots, proxy);
        service
    }
    fn register(self: &Arc<Self>, roots: &[String], proxy: async_channel::Sender<Incoming>) {
        let hwnd = self.hwnd;
        let w = Window {
            hwnd,
            pid: std::process::id(),
            nonce: getrandom::u64().unwrap_or(0) as usize | 1,
        };
        let result = self.listen(w, roots, proxy);
        if let Some(req) = self.initial.lock().unwrap().as_ref() {
            let mut value = accepted(hwnd, false);
            if result.is_err() {
                value["reusable"] = false.into();
            }
            let _ = write(&mut io::stdout().lock(), &frame(&req.token, value));
        }
    }
    pub fn ready(&self) {
        *self.ready.lock().unwrap() = true;
        self.wake.notify_all();
    }
    pub fn finish(&self, mut value: Value) {
        let Some(token) = value["token"].as_str().map(str::to_owned) else {
            return;
        };
        let mut initial = self.initial.lock().unwrap();
        let cold = initial.as_ref().is_some_and(|req| req.token == token);
        value["reused"] = json!(!cold);
        windows::decorate(&mut value, self.hwnd, std::process::id());
        if cold {
            if initial.take().is_some_and(|x| x.wait) {
                // The client consumes this line now. Never wait for the window to close.
                let _ = write(&mut io::stdout().lock(), &value);
            }
        } else if let Some(tx) = self.reply.lock().unwrap().remove(&token) {
            let _ = tx.send(value);
        }
    }
    fn listen(
        self: &Arc<Self>,
        w: Window,
        roots: &[String],
        proxy: async_channel::Sender<Incoming>,
    ) -> Result<()> {
        let mut pipe = instance(w)?;
        let host = Arc::clone(self);
        windows::register(w.hwnd, w.nonce, roots)?;
        std::thread::Builder::new()
            .name("fileskiff-nav".into())
            .spawn(move || {
                loop {
                    let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), null_mut()) }
                        != 0
                        || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
                    if connected {
                        host.receive(&mut pipe, proxy.clone());
                        unsafe {
                            FlushFileBuffers(pipe.as_raw_handle());
                        }
                    }
                    unsafe {
                        DisconnectNamedPipe(pipe.as_raw_handle());
                    }
                    if !w.alive() {
                        break;
                    }
                }
            })
            .map_err(Failure::failed)?;
        Ok(())
    }
    fn receive(&self, pipe: &mut File, proxy: async_channel::Sender<Incoming>) {
        let mut pid = 0;
        if unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) } == 0
            || !window_context::peer(pid)
        {
            return;
        }
        let Ok(req) = read::<Incoming>(&mut BufReader::new(&*pipe), LIMIT) else {
            return;
        };
        if !valid(&req) {
            return;
        }
        let token = req.token.clone();
        let respond = |pipe: &mut File, v: Value| {
            let _ = write(pipe, &frame(&token, v));
        };
        // Fast mode reports acceptance. Only --wait-ready waits for the
        // native browser to verify its own directory and selection.
        if !req.wait {
            respond(pipe, accepted(self.hwnd, true));
        }
        let (ok, _) = self
            .wake
            .wait_timeout_while(self.ready.lock().unwrap(), Duration::from_secs(120), |r| {
                !*r
            })
            .unwrap();
        if !*ok {
            if req.wait {
                respond(pipe, Failure::busy().json(true));
            }
            return;
        }
        drop(ok);
        let (tx, rx) = mpsc::channel();
        if req.wait {
            self.reply.lock().unwrap().insert(token.clone(), tx);
        }
        let wait = req.wait;
        if proxy.send_blocking(req).is_err() {
            self.reply.lock().unwrap().remove(&token);
            if wait {
                respond(pipe, Failure::gone().json(true));
            }
        } else if wait {
            let result = rx
                .recv_timeout(Duration::from_secs(125))
                .unwrap_or_else(|_| Failure::timeout().json(false));
            self.reply.lock().unwrap().remove(&token);
            respond(pipe, result);
        }
    }
}

// A Rust/.NET caller may itself be a subprocess with extra inheritable
// pipes, even after redirecting the CLI's three stdio handles. Whitelist
// exactly the two private endpoints so no ancestor waits for the GUI to exit.
fn spawn_host(exe: &Path, budget: &Budget) -> Result<(u32, io::PipeWriter, io::PipeReader)> {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE_FLAG_INHERIT, SetHandleInformation},
        System::Threading::{
            CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
            InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
        },
    };
    let (reader, input) = io::pipe().map_err(Failure::failed)?;
    let (output, writer) = io::pipe().map_err(Failure::failed)?;
    let handles = [reader.as_raw_handle(), writer.as_raw_handle()];
    let name = exe.as_os_str().encode_wide().chain([0]).collect::<Vec<_>>();
    let mut line = wide("FileSkiff.exe --cli-host");
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    let mut proc = PROCESS_INFORMATION::default();
    let last = || Failure::failed(io::Error::last_os_error());
    // SAFETY: the startup block, attribute storage, handle array and buffers
    // stay alive through CreateProcessW. Delete the initialized list once,
    // including on a deadline race. The private endpoints close on return.
    unsafe {
        for h in handles {
            if SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) == 0 {
                return Err(last());
            }
        }
        let mut bytes = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes);
        if bytes == 0 {
            return Err(last());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        let list = storage.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(list, 1, 0, &mut bytes) == 0 {
            return Err(last());
        }
        startup.lpAttributeList = list;
        let started = (|| -> Result<()> {
            if UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                size_of_val(&handles),
                null_mut(),
                null(),
            ) == 0
            {
                return Err(last());
            }
            budget.commit()?;
            if CreateProcessW(
                name.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT,
                null(),
                null(),
                &startup.StartupInfo,
                &mut proc,
            ) == 0
            {
                let e = last();
                budget.state.store(0, Ordering::SeqCst);
                return Err(e);
            }
            CloseHandle(proc.hThread);
            CloseHandle(proc.hProcess);
            Ok(())
        })();
        DeleteProcThreadAttributeList(list);
        started?;
    }
    Ok((proc.dwProcessId, input, output))
}
