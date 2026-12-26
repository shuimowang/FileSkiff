//! Opt-in Windows service lifecycle. There are no caller-supplied paths,
//! service names, binaries, account names or arguments in the elevated entry.
pub(crate) mod identity;
use crate::i18n::t;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_CANCELLED, ERROR_SERVICE_ALREADY_RUNNING,
            ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, GetLastError,
            RPC_E_CHANGED_MODE, WAIT_OBJECT_0,
        },
        Storage::FileSystem::DELETE,
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            Services::*,
            Threading::{
                GetExitCodeProcess, OpenProcess, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
            },
        },
        UI::{
            Shell::{
                SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
    core::{PCWSTR, w},
};
type Result<T> = std::result::Result<T, String>;

const NAME: PCWSTR = w!("FileSkiffIndex");
const LABEL: PCWSTR = w!("FileSkiff Index");
const SERVICE_DIR: &str = "FileSkiffIndex";
const EXE: &str = "FileSkiffIndex.exe";
const OWNER: &str = "owner.sid";
const STAMP: &str = "service.sha256";
const READ: u32 = SERVICE_QUERY_CONFIG | SERVICE_QUERY_STATUS;
const MANAGE: u32 = READ | SERVICE_START | SERVICE_STOP | SERVICE_CHANGE_CONFIG | DELETE;
const MAX_IMAGE: u64 = 64 * 1024 * 1024;

fn conflict() -> String {
    t(
        "无法确认索引服务的归属或安装位置。",
        "Could not verify the index service owner or location.",
    )
    .into()
}
fn failed() -> String {
    t(
        "索引服务未能完成更改。",
        "The index service change did not complete.",
    )
    .into()
}
fn timeout() -> String {
    t(
        "索引服务没有及时响应。",
        "The index service did not respond in time.",
    )
    .into()
}
fn io_error() -> String {
    io::Error::last_os_error().to_string()
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn expected() -> &'static str {
    static HASH: OnceLock<String> = OnceLock::new();
    HASH.get_or_init(|| digest(super::SERVICE_BYTES))
}

struct Service(SC_HANDLE);
impl Drop for Service {
    fn drop(&mut self) {
        unsafe {
            CloseServiceHandle(self.0);
        }
    }
}

impl Service {
    fn manager(create: bool) -> Result<Self> {
        let rights = SC_MANAGER_CONNECT | if create { SC_MANAGER_CREATE_SERVICE } else { 0 };
        let h = unsafe { OpenSCManagerW(null(), null(), rights) };
        if h.is_null() {
            Err(io_error())
        } else {
            Ok(Self(h))
        }
    }

    fn lookup(&self, rights: u32) -> Result<Option<Self>> {
        let h = unsafe { OpenServiceW(self.0, NAME, rights) };
        if !h.is_null() {
            return Ok(Some(Self(h)));
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) {
            Ok(None)
        } else {
            Err(err.to_string())
        }
    }

    fn create(&self, command: &str) -> Result<Self> {
        let cmd: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
        // No user-selected image or command-line options. The service is not
        // started until its privilege set has been restricted.
        let h = unsafe {
            CreateServiceW(
                self.0,
                NAME,
                LABEL,
                MANAGE,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                cmd.as_ptr(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
            )
        };
        if h.is_null() {
            return Err(io_error());
        }
        Ok(Self(h))
    }

    fn validate(&self, command: &str) -> Result<()> {
        let mut buf = [0usize; 8192 / size_of::<usize>()];
        let mut needed = 0;
        let cfg = buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        if unsafe { QueryServiceConfigW(self.0, cfg, size_of_val(&buf) as _, &mut needed) } == 0 {
            return Err(io_error());
        }
        let cfg = unsafe { &*cfg };
        let matches = |ptr: PCWSTR, text: &str| {
            if ptr.is_null() {
                return false;
            }
            let n = text.encode_utf16().count() + 1;
            let a = buf.as_ptr() as usize;
            let b = ptr as usize;
            if b < a || b % 2 != 0 || b.saturating_add(n * 2) > a + size_of_val(&buf) {
                return false;
            }
            unsafe { std::slice::from_raw_parts(ptr, n) }
                .iter()
                .copied()
                .eq(text.encode_utf16().chain(Some(0)))
        };
        if cfg.dwServiceType != SERVICE_WIN32_OWN_PROCESS
            || !matches(cfg.lpBinaryPathName, command)
            || !matches(cfg.lpServiceStartName, "LocalSystem")
            || !matches(cfg.lpDisplayName, "FileSkiff Index")
        {
            return Err(conflict());
        }
        Ok(())
    }

    fn configure(&self) -> Result<()> {
        // No backup/restore or impersonation privilege. The index UI and
        // queries always run under the interactive user's standard token.
        let mut privilege: Vec<u16> = "SeChangeNotifyPrivilege\0\0".encode_utf16().collect();
        let names = SERVICE_REQUIRED_PRIVILEGES_INFOW {
            pmszRequiredPrivileges: privilege.as_mut_ptr(),
        };
        if unsafe {
            ChangeServiceConfig2W(
                self.0,
                SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO,
                (&raw const names).cast(),
            )
        } == 0
        {
            return Err(io_error());
        }
        if unsafe {
            ChangeServiceConfigW(
                self.0,
                SERVICE_NO_CHANGE,
                SERVICE_AUTO_START,
                SERVICE_NO_CHANGE,
                null(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
                null(),
            )
        } == 0
        {
            return Err(io_error());
        }
        Ok(())
    }

    fn state(&self) -> Result<SERVICE_STATUS_PROCESS> {
        let mut p = SERVICE_STATUS_PROCESS::default();
        let mut n = 0;
        if unsafe {
            QueryServiceStatusEx(
                self.0,
                SC_STATUS_PROCESS_INFO,
                (&raw mut p).cast(),
                size_of_val(&p) as _,
                &mut n,
            )
        } == 0
        {
            return Err(io_error());
        }
        Ok(p)
    }

    fn wait(&self, want: u32) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let s = self.state()?;
            if s.dwCurrentState == want {
                return Ok(());
            }
            if want == SERVICE_RUNNING && s.dwCurrentState == SERVICE_STOPPED {
                return Err(format!(
                    "{} ({}, {})",
                    failed(),
                    s.dwWin32ExitCode,
                    s.dwServiceSpecificExitCode
                ));
            }
            if Instant::now() >= until {
                return Err(timeout());
            }
            std::thread::sleep(Duration::from_millis(110));
        }
    }
    fn start(&self) -> Result<()> {
        if self.state()?.dwCurrentState == SERVICE_STOP_PENDING {
            self.wait(SERVICE_STOPPED)?;
        }
        if unsafe { StartServiceW(self.0, 0, null()) } == 0
            && unsafe { GetLastError() } != ERROR_SERVICE_ALREADY_RUNNING
        {
            return Err(io_error());
        }
        self.wait(SERVICE_RUNNING)
    }

    fn stop(&self) -> Result<()> {
        let mut state = self.state()?;
        if state.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if state.dwCurrentState == SERVICE_START_PENDING {
            self.wait(SERVICE_RUNNING)?;
            state = self.state()?;
        }
        // SCM may report STOPPED just before the image is unmapped. Hold
        // only a wait handle obtained while this own-process service runs.
        let process = if state.dwCurrentState == SERVICE_RUNNING && state.dwProcessId != 0 {
            let handle = unsafe { OpenProcess(SYNCHRONIZATION_SYNCHRONIZE, 0, state.dwProcessId) };
            (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
        } else {
            None
        };
        if state.dwCurrentState != SERVICE_STOP_PENDING
            && unsafe {
                ControlService(self.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default())
            } == 0
            && unsafe { GetLastError() } != ERROR_SERVICE_NOT_ACTIVE
        {
            return Err(io_error());
        }
        self.wait(SERVICE_STOPPED)?;
        if let Some(process) = process
            && unsafe { WaitForSingleObject(process.as_raw_handle(), 4_000) } != WAIT_OBJECT_0
        {
            return Err(timeout());
        }
        Ok(())
    }
    fn remove(&self) -> Result<()> {
        self.stop()?;
        if unsafe { DeleteService(self.0) } == 0 {
            return Err(io_error());
        }
        Ok(())
    }
}

struct Installation {
    // Directory handles deny relocation while checking, creating or launching.
    _parent: File,
    folder: PathBuf,
    command: String,
    user: String,
}

impl Installation {
    fn new(user: String) -> Result<Self> {
        let parent = identity::program_files()?;
        let guard = identity::directory(&parent)?;
        let folder = parent.join(SERVICE_DIR);
        let path = folder.join(EXE);
        let command = format!("\"{}\"", path.to_str().ok_or_else(conflict)?);
        Ok(Self {
            _parent: guard,
            folder,
            command,
            user,
        })
    }

    fn verify(&self) -> Result<(File, Vec<u8>)> {
        let guard = identity::directory(&self.folder)?;
        let owner = identity::read(&self.folder.join(OWNER), 256)?;
        if owner != self.user.as_bytes() {
            return Err(conflict());
        }
        let image = identity::read(&self.folder.join(EXE), MAX_IMAGE)?;
        let stamp = identity::read(&self.folder.join(STAMP), 64)?;
        if stamp != digest(&image).as_bytes() {
            return Err(conflict());
        }
        Ok((guard, image))
    }

    fn clean(&self, guard: File) -> Result<()> {
        for name in [EXE, STAMP, OWNER] {
            fs::remove_file(self.folder.join(name)).map_err(|e| e.to_string())?;
        }
        drop(guard);
        // Never recursively delete a service directory.
        fs::remove_dir(&self.folder).map_err(|e| e.to_string())
    }

    fn stage(&self) -> Result<File> {
        identity::create(&self.folder, None)?;
        let guard = identity::directory(&self.folder)?;
        let mut written = Vec::new();
        for (name, bytes) in [
            (OWNER, self.user.as_bytes()),
            (STAMP, expected().as_bytes()),
            (EXE, super::SERVICE_BYTES),
        ] {
            let path = self.folder.join(name);
            if let Err(e) = identity::create(&path, Some(bytes)) {
                for path in written {
                    let _ = fs::remove_file(path);
                }
                drop(guard);
                let _ = fs::remove_dir(&self.folder);
                return Err(e);
            }
            written.push(path);
        }
        Ok(guard)
    }

    fn replace(&self, image: &[u8]) -> Result<()> {
        // Staging files are always newly created under the protected folder.
        for (name, bytes) in [(EXE, image), (STAMP, digest(image).as_bytes())] {
            let stage = self.folder.join(format!("{name}.installing"));
            identity::create(&stage, Some(bytes))?;
            if let Err(error) = fs::rename(&stage, self.folder.join(name)) {
                let _ = fs::remove_file(stage);
                return Err(error.to_string());
            }
        }
        Ok(())
    }
}

struct State {
    installed: bool,
    owner: bool,
    compatible: bool,
    pid: Option<u32>,
}

fn inspect() -> Result<State> {
    let user = identity::user()?;
    let target = Installation::new(user)?;
    let scm = Service::manager(false)?;
    let svc = scm.lookup(READ)?;
    let installed = svc.is_some() || fs::symlink_metadata(&target.folder).is_ok();
    if !installed {
        return Ok(State {
            installed: false,
            owner: true,
            compatible: false,
            pid: None,
        });
    }
    let unknown = State {
        installed: true,
        owner: false,
        compatible: false,
        pid: None,
    };
    if let Some(service) = &svc
        && service.validate(&target.command).is_err()
    {
        return Ok(unknown);
    }
    let Ok((_guard, image)) = target.verify() else {
        return Ok(unknown);
    };
    let pid = if let Some(service) = &svc {
        let state = service.state()?;
        (state.dwCurrentState == SERVICE_RUNNING && state.dwProcessId != 0)
            .then_some(state.dwProcessId)
    } else {
        None
    };
    Ok(State {
        installed,
        owner: true,
        compatible: svc.is_some() && image == super::SERVICE_BYTES,
        pid,
    })
}

pub(super) fn status() -> Result<Value> {
    let s = inspect()?;
    Ok(
        json!({"installed":s.installed,"owner":s.owner,"running":s.pid.is_some(),
        "compatible":s.compatible,"available":s.owner,"enabled":s.installed && s.owner}),
    )
}

pub(super) fn running_pid() -> Option<u32> {
    let s = inspect().ok()?;
    if s.compatible { s.pid } else { None }
}

// Uninstalling a portable copy must not require a working service manager.
// A machine with no verified installation for this account has nothing to
// remove. The elevated removal path independently verifies the SCM record.
pub(super) fn owns_files() -> bool {
    identity::user()
        .and_then(Installation::new)
        .and_then(|target| target.verify())
        .is_ok()
}

pub(super) fn start() -> Result<()> {
    let s = inspect()?;
    if !s.compatible {
        return Err(conflict());
    }
    if s.pid.is_some() {
        return Ok(());
    }
    let target = Installation::new(identity::user()?)?;
    let svc = Service::manager(false)?
        .lookup(READ | SERVICE_START)?
        .ok_or_else(failed)?;
    svc.validate(&target.command)?;
    svc.start()
}

pub(super) fn elevated(enable: bool) -> Result<()> {
    let target = Installation::new(identity::installer_user()?)?;
    let manager = Service::manager(enable)?;
    let current = manager.lookup(MANAGE)?;
    if let Some(service) = &current {
        service.validate(&target.command)?;
    }
    let prior = match fs::symlink_metadata(&target.folder) {
        Ok(_) => Some(target.verify()?),
        Err(e) if e.kind() == io::ErrorKind::NotFound && current.is_none() => None,
        _ => return Err(conflict()),
    };
    if !enable {
        if let Some(service) = current {
            service.remove()?;
        }
        if let Some((guard, _)) = prior {
            target.clean(guard)?;
        }
        return Ok(());
    }
    if let (Some(service), Some((_guard, old))) = (&current, prior.as_ref()) {
        if old == super::SERVICE_BYTES {
            return service.start();
        }
        service.stop()?;
        let update = target
            .replace(super::SERVICE_BYTES)
            .and_then(|_| service.configure())
            .and_then(|_| service.start());
        if let Err(error) = update {
            // The only rollback image is the verified former binary held
            // in memory. Never run an image received from the caller.
            if service.stop().is_ok() && target.replace(old).is_ok() {
                let _ = service.start();
            }
            return Err(error);
        }
        return Ok(());
    }
    let guard = if let Some((guard, old)) = prior {
        if old != super::SERVICE_BYTES {
            target.replace(super::SERVICE_BYTES)?;
        }
        guard
    } else {
        target.stage()?
    };
    let create = manager.create(&target.command).and_then(|service| {
        if let Err(e) = service.configure().and_then(|_| service.start()) {
            service.remove()?;
            return Err(e);
        }
        Ok(())
    });
    if let Err(error) = create {
        if manager.lookup(READ)?.is_none() {
            target.clean(guard)?;
        }
        return Err(error);
    }
    Ok(())
}

pub(super) fn set(enable: bool, hwnd: isize) -> Result<()> {
    let before = inspect()?;
    if !before.owner {
        return Err(conflict());
    }
    if !enable && !before.installed {
        return Ok(());
    }
    if enable && before.compatible && before.pid.is_some() {
        return Ok(());
    }
    let app = std::env::current_exe().map_err(|e| e.to_string())?;
    let current = identity::wide(&app);
    let dir = identity::wide(&identity::program_files()?);
    let mut request = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as _,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: hwnd as _,
        lpFile: current.as_ptr(),
        lpDirectory: dir.as_ptr(),
        lpVerb: w!("runas"),
        lpParameters: if enable {
            w!("--fileskiff-index-install")
        } else {
            w!("--fileskiff-index-remove")
        },
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    let init = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _) };
    if init < 0 && init != RPC_E_CHANGED_MODE {
        return Err(failed());
    }
    let sent = unsafe { ShellExecuteExW(&mut request) };
    let err = io::Error::last_os_error();
    if init >= 0 {
        unsafe { CoUninitialize() };
    }
    if sent == 0 {
        if err.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            return Err(t("已取消更改索引服务。", "Index service change canceled.").into());
        }
        return Err(err.to_string());
    }
    if request.hProcess.is_null() {
        return Err(failed());
    }
    let mut code = 1;
    let ok = unsafe {
        let done = WaitForSingleObject(request.hProcess, 120_000) == WAIT_OBJECT_0
            && GetExitCodeProcess(request.hProcess, &mut code) != 0;
        CloseHandle(request.hProcess);
        done
    };
    if !ok {
        return Err(timeout());
    }
    if code != 0 {
        return Err(format!("{} ({code})", failed()));
    }
    let after = inspect()?;
    let changed = if enable {
        after.compatible && after.pid.is_some()
    } else {
        !after.installed
    };
    if changed { Ok(()) } else { Err(failed()) }
}
