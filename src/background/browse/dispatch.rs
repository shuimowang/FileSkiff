//! FileSkiff side of the handoff. Only the caller handles the source window.
use crate::{automation, files::path_key, window_context};
use serde_json::Value;
use std::{
    io::{BufReader, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{AllowSetForegroundWindow, IsIconic, IsWindowVisible},
};

struct Handoff<'a> {
    live: &'a AtomicBool,
    deadline: Instant,
}

// Keep just the confirmed pane, not the other tabs or their paths. The caller
// rechecks it after reading Explorer again, immediately before closing it.
#[derive(PartialEq, Eq)]
pub(super) struct Receipt {
    pub(super) hwnd: isize,
    pid: u32,
    tab: String,
    pane: String,
    view: String,
    path: Option<String>,
    selection: Vec<String>,
}

impl Receipt {
    fn capture(state: &Value) -> Option<Self> {
        let hwnd = state["hwnd"].as_str()?.parse::<isize>().ok()?;
        let pid = u32::try_from(state["pid"].as_u64()?).ok()?;
        let tab = state["activeTabId"].as_str()?;
        let pane = state["activePane"].as_str()?;
        let view = state["view"].as_str()?;
        let path = state.get("path")?.as_str().map(str::to_owned);
        let entries = state["selection"].as_array()?;
        if hwnd == 0
            || pid == 0
            || tab.is_empty()
            || !matches!(pane, "left" | "right")
            || state["truncated"] != false
            || state["selectionCount"].as_u64()? != entries.len() as u64
            || (matches!(view, "directory" | "search")
                && (state["ready"] != true || path.is_none()))
        {
            return None;
        }
        let selection = entries
            .iter()
            .map(|s| s.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            hwnd,
            pid,
            tab: tab.into(),
            pane: pane.into(),
            view: view.into(),
            path,
            selection,
        })
    }

    fn unchanged(&self, state: &Value) -> bool {
        state["activeTabId"] == self.tab.as_str()
            && state["activePane"] == self.pane.as_str()
            && state["view"] == self.view.as_str()
            && (state["ready"] == true || !matches!(self.view.as_str(), "directory" | "search"))
            && state
                .get("path")
                .is_some_and(|p| p.as_str() == self.path.as_deref())
            && state["truncated"] == false
            && state["selectionCount"].as_u64() == Some(self.selection.len() as u64)
            && state["selection"].as_array().is_some_and(|items| {
                items
                    .iter()
                    .map(Value::as_str)
                    .eq(self.selection.iter().map(|s| Some(s.as_str())))
            })
    }

    pub(super) fn verify(&self) -> bool {
        window_context::window_pid(self.hwnd) == Ok(self.pid)
            && window_context::peer(self.pid)
            && window_context::protocol_snapshot(self.hwnd, self.pid)
                .is_ok_and(|state| self.unchanged(&state))
            && unsafe { IsWindowVisible(self.hwnd as _) != 0 && IsIconic(self.hwnd as _) == 0 }
    }
}

impl<'a> Handoff<'a> {
    fn new(live: &'a AtomicBool) -> Option<Self> {
        window_context::ordinary_client().then(|| Self {
            live,
            deadline: Instant::now() + Duration::from_secs(5),
        })
    }

    fn remaining(&self) -> Option<Duration> {
        self.live.load(Ordering::Acquire).then_some(())?;
        self.deadline.checked_duration_since(Instant::now())
    }

    // A single deadline covers startup, both pipe directions and publication.
    // Cancellation never kills a UI process or retries an accepted request.
    fn request(&self, args: &[&str], input: Option<Vec<u8>>) -> Option<Value> {
        let exe = std::env::current_exe().ok()?;
        if !exe.is_absolute() || input.as_ref().is_some_and(|v| v.len() > automation::LIMIT) {
            return None;
        }
        let id = automation::unique();
        let ms = self.remaining()?.as_millis().max(1).to_string();
        let mut child = Command::new(exe)
            .args(args)
            .args([
                "--json",
                "--no-dialog",
                "--timeout-ms",
                &ms,
                "--request-id",
                &id,
            ])
            .env_remove("FILESKIFF_DIALOG_ORIGIN")
            .env_remove("FILESKIFF_DIALOG_RETURN")
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        // The shell decides whether this foreground grant is available.
        // Limit it to our own client and never to unrelated applications.
        unsafe {
            AllowSetForegroundWindow(child.id());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("fileskiff-handoff".into())
            .spawn(move || {
                let Some(mut stdin) = child.stdin.take() else {
                    return;
                };
                if let Some(bytes) = input
                    && stdin.write_all(&bytes).is_err()
                {
                    return;
                }
                drop(stdin);
                let Some(stdout) = child.stdout.take() else {
                    return;
                };
                if let Ok(value) = automation::transport::read::<Value>(
                    &mut BufReader::new(stdout),
                    2 * automation::LIMIT,
                ) {
                    let _ = tx.send(value);
                }
            })
            .ok()?;
        loop {
            match rx.recv_timeout(self.remaining()?.min(Duration::from_millis(40))) {
                Ok(reply) => {
                    self.remaining()?;
                    return (reply["requestId"].as_str() == Some(id.as_str())).then_some(reply);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => return None,
            }
        }
    }

    fn confirm(
        &self,
        reply: &Value,
        source: isize,
        expected: Option<(&Path, &[PathBuf])>,
    ) -> Option<Receipt> {
        if reply["ok"] != true || reply["status"] != "ready" || reply["partial"] != false {
            return None;
        }
        let receipt = Receipt::capture(reply)?;
        let hwnd = receipt.hwnd;
        if hwnd == source
            || reply["tabId"] != receipt.tab.as_str()
            || expected.is_some_and(|(folder, selection)| !matches(reply, folder, selection))
        {
            return None;
        }
        // Never infer success from a process start or a stale matching folder.
        // A cold GPUI window can publish its first snapshot before it is shown.
        loop {
            self.remaining()?;
            if window_context::window_pid(hwnd).ok()? != receipt.pid {
                return None;
            }
            if unsafe { IsWindowVisible(hwnd as _) != 0 && IsIconic(hwnd as _) == 0 } {
                break;
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        if !receipt.verify() {
            return None;
        }
        self.remaining()?;
        Some(receipt)
    }
}

fn matches(state: &Value, folder: &Path, selection: &[PathBuf]) -> bool {
    if state["ready"] != true
        || state["view"] != "directory"
        || state["truncated"] != false
        || state["selectionCount"].as_u64() != Some(selection.len() as u64)
        || !state["path"]
            .as_str()
            .is_some_and(|p| path_key(Path::new(p)) == path_key(folder))
    {
        return false;
    }
    let Some(actual) = state["selection"].as_array() else {
        return false;
    };
    let mut wanted: std::collections::HashSet<_> = selection.iter().map(|p| path_key(p)).collect();
    actual.len() == selection.len()
        && actual.iter().all(|p| {
            p.as_str()
                .is_some_and(|s| wanted.remove(&path_key(Path::new(s))))
        })
}

pub(super) fn open(
    folder: &Path,
    selection: &[PathBuf],
    shell_hwnd: isize,
    live: &AtomicBool,
) -> Option<Receipt> {
    let work = Handoff::new(live)?;
    let dir = path_key(folder);
    if !folder.is_absolute()
        || selection.len() > 20_000
        || selection
            .iter()
            .any(|p| !p.is_absolute() || p.parent().is_none_or(|d| path_key(d) != dir))
    {
        return None;
    }
    // Feed literal paths via an anonymous pipe, including spaces and Unicode.
    let (mode, batch) = if selection.is_empty() {
        ("--open", serde_json::to_vec(&[folder]).ok()?)
    } else {
        ("--select", serde_json::to_vec(selection).ok()?)
    };
    let reply = work.request(
        &[mode, "--paths-file", "-", "--reuse", "--wait-ready"],
        Some(batch),
    )?;
    work.confirm(&reply, shell_hwnd, Some((folder, selection)))
}

pub(super) fn home(live: &AtomicBool) -> Option<Receipt> {
    let work = Handoff::new(live)?;
    let active = work.request(&["--query", "active"], None)?;
    if active["ok"] == true {
        let before = Receipt::capture(&active)?;
        let handle = active["hwnd"].as_str()?;
        let reply = work.request(&["--activate", "--window", handle, "--wait-ready"], None)?;
        let receipt = work.confirm(&reply, 0, None)?;
        return (receipt == before).then_some(receipt);
    }
    if active["error"] != "window_not_found" {
        return None;
    }
    let reply = work.request(
        &["--open", "shell:desktop", "--reuse", "--wait-ready"],
        None,
    )?;
    work.confirm(&reply, 0, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receipt_rejects_a_changed_or_incomplete_destination() {
        let state = serde_json::json!({
            "hwnd":"4","pid":12,"activeTabId":"tab-1","activePane":"left",
            "view":"directory","ready":true,"truncated":false,"path":"D:\\下载",
            "selectionCount":1,"selection":["D:\\下载\\A.txt"]
        });
        let receipt = Receipt::capture(&state).unwrap();
        assert!(receipt.unchanged(&state));
        for (key, value) in [
            ("activeTabId", serde_json::json!("tab-2")),
            ("activePane", serde_json::json!("right")),
            ("path", serde_json::json!("D:\\另一个目录")),
            ("selection", serde_json::json!(["D:\\下载\\B.txt"])),
            ("selectionCount", serde_json::json!(0)),
            ("ready", serde_json::json!(false)),
            ("truncated", serde_json::json!(true)),
            ("view", serde_json::json!("search")),
        ] {
            let mut changed = state.clone();
            changed[key] = value;
            assert!(!receipt.unchanged(&changed));
        }
    }

    #[test]
    fn handoff_requires_the_complete_active_selection() {
        let folder = Path::new(r"D:\文 件");
        let paths = [folder.join("A,1.txt"), folder.join("子目录")];
        let state = serde_json::json!({
            "view":"directory","ready":true,"truncated":false,"path":folder,
            "selectionCount":2,"selection":[paths[1], paths[0]]
        });
        assert!(matches(&state, folder, &paths));
        assert!(!matches(&state, Path::new(r"D:\其他"), &paths));
        for patch in [
            serde_json::json!({"ready":false}),
            serde_json::json!({"truncated":true}),
            serde_json::json!({"selectionCount":3}),
            serde_json::json!({"selection":[paths[1]]}),
            serde_json::json!({"selection":[paths[1], paths[1]]}),
            serde_json::json!({"view":"search"}),
        ] {
            let mut changed = state.clone();
            changed
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            assert!(!matches(&changed, folder, &paths));
        }
    }
}
