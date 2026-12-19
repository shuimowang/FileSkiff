//! One optional, one-shot browser for opening a folder from the desktop.
//! The child has no navigation endpoint until the parent hands it a real
//! request. Closing the pipe also tears it down on desktop exit or a crash.
use super::*;
use std::io::Read;
use std::os::windows::{io::AsRawHandle, process::CommandExt};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, mpsc};
use windows_sys::Win32::System::{
    Console::{GetStdHandle, STD_INPUT_HANDLE},
    Pipes::{GetNamedPipeServerProcessId, PeekNamedPipe},
    SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
};

struct Spare {
    child: Child,
    created: Instant,
    ready: bool,
}
static SLOT: Mutex<Option<Spare>> = Mutex::new(None);

fn memory_ok(already_loaded: bool, available: u64, load: u32) -> bool {
    // Hysteresis prevents creating and discarding a renderer in a loop.
    if already_loaded {
        available >= 768 << 20 && load < 95
    } else {
        available >= 1280 << 20 && load < 92
    }
}
fn room(loaded: bool) -> bool {
    let mut stat = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe {
        GlobalMemoryStatusEx(&mut stat) != 0
            && memory_ok(loaded, stat.ullAvailPhys, stat.dwMemoryLoad)
    }
}
fn spawn(roots: &[String]) -> io::Result<Spare> {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.arg("--desktop-prime");
    for root in roots {
        cmd.arg("--index-root").arg(root);
    }
    let child = cmd
        .creation_flags(0x08000000)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Spare {
        child,
        created: Instant::now(),
        ready: false,
    })
}

impl Spare {
    fn loaded(&mut self) -> bool {
        if self.ready {
            return true;
        }
        let Some(out) = &mut self.child.stdout else {
            return false;
        };
        let mut count = 0;
        if unsafe {
            PeekNamedPipe(
                out.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut count,
                std::ptr::null_mut(),
            )
        } != 0
            && count > 0
        {
            let mut marker = [0; 1];
            self.ready = out.read_exact(&mut marker).is_ok() && marker == [b'+'];
        }
        self.ready
    }
}

// The only process that maintains a spare is the desktop surface. Do not
// poll from its input thread or start another when a browser already exists.
pub(crate) fn supervise(roots: Vec<String>) -> Option<mpsc::Sender<()>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("fileskiff-warmup".into())
        .spawn(move || {
            let mut next = Instant::now();
            let mut delay = Duration::ZERO;
            while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(delay) {
                delay = Duration::from_millis(700);
                let loaded = SLOT.lock().unwrap().is_some();
                if !room(loaded) || windows::has_browser(&roots) {
                    SLOT.lock().unwrap().take();
                    continue;
                }
                if loaded {
                    let mut lock = SLOT.lock().unwrap();
                    if let Some(spare) = lock.as_mut()
                        && (spare.child.try_wait().ok().flatten().is_some()
                            || (!spare.loaded()
                                && spare.created.elapsed() > Duration::from_secs(18)))
                    {
                        lock.take();
                        next = Instant::now() + Duration::from_secs(60);
                    }
                    continue;
                }
                if Instant::now() < next {
                    continue;
                }
                match spawn(&roots) {
                    Ok(child) => {
                        *SLOT.lock().unwrap() = Some(child);
                    }
                    Err(_) => next = Instant::now() + Duration::from_secs(60),
                }
            }
            SLOT.lock().unwrap().take();
        })
        .ok()?;
    Some(tx)
}

pub(super) fn take(req: &Incoming) -> Option<Child> {
    if !eligible(req) {
        return None;
    }
    let mut spare = SLOT.lock().ok()?.take()?;
    if spare.child.try_wait().ok()?.is_some() || !spare.loaded() {
        return None;
    }
    Some(spare.child)
}

pub(crate) fn eligible(req: &Incoming) -> bool {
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

pub(crate) fn parent() -> bool {
    let mut id = 0;
    unsafe {
        GetNamedPipeServerProcessId(GetStdHandle(STD_INPUT_HANDLE), &mut id) != 0
            && id != std::process::id()
            && window_context::peer(id)
    }
}

pub(crate) fn low_memory(web: &wry::WebView, low: bool) {
    use ::windows::core::Interface;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW as LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL as NORMAL, ICoreWebView2_19,
    };
    use wry::WebViewExtWindows;
    if let Ok(view) = web.webview().cast::<ICoreWebView2_19>() {
        unsafe {
            let _ = view.SetMemoryUsageTargetLevel(if low { LOW } else { NORMAL });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_pressure_disables_preparation_without_flapping() {
        assert!(memory_ok(false, 2 << 30, 70));
        assert!(!memory_ok(false, 1024 << 20, 89));
        assert!(memory_ok(true, 1024 << 20, 89));
        assert!(!memory_ok(true, 600 << 20, 90));
        assert!(!memory_ok(true, 2 << 30, 95));
    }
}
