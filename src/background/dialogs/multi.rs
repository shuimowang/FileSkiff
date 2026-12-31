//! The Open caption and edit control look identical for single and
//! multiple selection. Only opt in after querying the actual Shell list.
use super::{target::Identity, *};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::{
    Foundation::HWND as WindowHandle,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    },
    UI::Accessibility::{
        CUIAutomation8, IUIAutomation2, IUIAutomationSelectionPattern, UIA_ListControlTypeId,
        UIA_SelectionPatternId,
    },
};
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Release);
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn query(list: isize, pid: u32) -> windows::core::Result<bool> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apt = Apartment;
        let client: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        client.SetConnectionTimeout(320)?;
        client.SetTransactionTimeout(320)?;
        let element = client.ElementFromHandle(WindowHandle(list as HWND))?;
        if element.CurrentProcessId()? as u32 != pid
            || element.CurrentControlType()? != UIA_ListControlTypeId
            || element.CurrentClassName()? != "UIItemsView"
            || element.CurrentFrameworkId()? != "DirectUI"
        {
            return Ok(false);
        }
        let pattern: IUIAutomationSelectionPattern =
            element.GetCurrentPatternAs(UIA_SelectionPatternId)?;
        Ok(pattern.CurrentCanSelectMultiple()?.as_bool())
    }
}

/// Identifies the original owner and list. A replacement list or a stale
/// result cannot turn a fresh single-file request into a multi-file upload.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Grant {
    owner: Identity,
    list: isize,
    pid: u32,
}
impl Grant {
    pub(super) fn probe(target: Target, owner: Option<Identity>) -> Option<Self> {
        let owner = owner?;
        if target.kind != Kind::Open || target.application()? != "chrome.exe" {
            return None;
        }
        // The UIA provider lives outside FileSkiff. A slow provider must
        // neither hold up the tray nor create an unbounded number of workers.
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 2).then_some(n + 1)
            })
            .ok()?;
        let slot = Slot;
        let (send, recv) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("dialog-selection-mode".into())
            .spawn(move || {
                let _slot = slot;
                // Explorer can create its list a few frames after the edit.
                // Only retry unavailability. An explicit single-selection
                // answer is binding for this invocation.
                let until = Instant::now() + Duration::from_millis(480);
                loop {
                    if target.caller() != Some(owner) {
                        return;
                    }
                    if let Some((list, pid)) = target.chrome_items(owner)
                        && let Ok(allow) = query(list, pid)
                    {
                        let _ = send.send(allow.then_some((list, pid)));
                        return;
                    }
                    if Instant::now() >= until {
                        return;
                    }
                    thread::sleep(Duration::from_millis(24));
                }
            })
            .ok()?;
        let (list, pid) = recv.recv_timeout(Duration::from_millis(600)).ok()??;
        if target.chrome_items(owner) != Some((list, pid)) {
            return None;
        }
        Some(Self { owner, list, pid })
    }
    pub(super) fn current(self, target: Target) -> bool {
        target.chrome_items(self.owner) == Some((self.list, self.pid))
    }
}

fn format_files(result: &serde_json::Value, filter: Option<&str>) -> Option<String> {
    if result["ok"] != true
        || result["cancelled"] != false
        || !result["error"].is_null()
        || result.get("nativeCancelSent").is_some()
    {
        return None;
    }
    let paths = crate::strings(result, "paths").ok()?;
    if paths.len() < 2 {
        return None;
    }
    let batch = paths
        .iter()
        .map(|s| crate::picker::absolute(s))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let text = crate::picker::dialog_filenames(&batch).ok()?;
    if !crate::picker::matches_filter(filter, &batch) || !batch.iter().all(|p| p.is_file()) {
        return None;
    }
    Some(text)
}

/// Never route a multi-path receipt to the single selection fallback.
/// Recheck the control after the user finishes navigating the GPUI picker.
pub(super) fn receive(
    before: &Snapshot,
    grant: Option<Grant>,
    code: i32,
    bytes: &[u8],
) -> Option<Decision> {
    if let Some(one) = decision(code, bytes, before.target.kind) {
        if let Decision::Choose(path) = &one
            && before.target.kind == Kind::Open
        {
            let paths = [crate::picker::absolute(path).ok()?];
            crate::picker::dialog_filenames(&paths).ok()?;
            if !crate::picker::matches_filter(before.filter.as_deref(), &paths) {
                return None;
            }
        }
        return Some(one);
    }
    let grant = grant?;
    if code != 0 || before.target.kind != Kind::Open {
        return None;
    }
    let text = format_files(
        &serde_json::from_slice(bytes).ok()?,
        before.filter.as_deref(),
    )?;
    if Grant::probe(before.target, Some(grant.owner)) != Some(grant) {
        return None;
    }
    Some(Decision::Multiple(text, grant))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_complete_matching_batches_preserve_exact_paths_and_order() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("A 1").join("资料,🛶.txt");
        let second = dir.path().join("B").join("资料,🛶.txt");
        for p in [&first, &second] {
            std::fs::create_dir(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"fixture").unwrap();
        }
        let body = json!({"ok":true,"cancelled":false,"paths":[first,second]});
        assert_eq!(
            format_files(&body, Some("*.txt")).unwrap(),
            format!("\"{}\" \"{}\"", first.display(), second.display())
        );
        assert!(format_files(&body, Some("*.zip")).is_none());
        for (key, v) in [
            ("cancelled", json!(true)),
            ("nativeCancelSent", json!(true)),
            ("error", json!("ignored")),
            ("ok", json!(false)),
        ] {
            let mut broken = body.clone();
            broken[key] = v;
            assert!(format_files(&broken, None).is_none());
        }
        std::fs::remove_file(&second).unwrap();
        assert!(format_files(&body, None).is_none());
    }

    #[test]
    fn shell_cannot_expand_retarget_or_truncate_paths() {
        use std::path::PathBuf;
        let name = PathBuf::from(r"C:\工作\one.txt");
        for bad in [
            r"C:\a\%PATH%.txt",
            r"C:\b\file.LNK",
            r#"C:\a\a".txt"#,
            "C:\\bad\nname",
            r"..\outside",
        ] {
            assert!(crate::picker::dialog_filenames(&[name.clone(), bad.into()]).is_err());
        }
        assert!(crate::picker::dialog_filenames(&vec![name; 4096]).is_err());
    }
}
