//! Hand a captured file gesture off to Windows without touching the clipboard.
use super::{GlobalBlock, drop_files};
use crate::{i18n::t, shelf};
use serde_json::Value;
use std::{cell::Cell, path::Path};
use windows::Win32::{
    Foundation::{HGLOBAL, HWND},
    System::{
        Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL},
        Ole::{CF_HDROP, DROPEFFECT_COPY, IDropSource},
    },
    UI::Shell::{SHCreateDataObject, SHDoDragDrop},
};
use windows_sys::Win32::{
    Foundation::{HWND as RawWindow, POINT},
    Graphics::Gdi::ClientToScreen,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetCapture, ReleaseCapture, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
        },
        WindowsAndMessaging::{
            GA_ROOT, GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetCursorPos, GetSystemMetrics,
            GetWindowLongPtrW, GetWindowThreadProcessId, SM_SWAPBUTTON, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WindowFromPoint,
        },
    },
};

pub(crate) struct Prepared {
    bytes: Vec<u8>,
    // Pin the selected identities until the receiving application takes the drop.
    _sources: shelf::Guard,
}

pub(crate) fn prepare(args: &Value) -> Result<Prepared, String> {
    // shelf::hold also serves non-shelf consumers, where the ticket is optional.
    if !args["shelf"].is_object() {
        return Err(t("请先选择暂存项。", "Select items on the shelf.").into());
    }
    let paths = crate::strings(args, "paths")?;
    let guard = shelf::hold(args, &paths)?;
    Ok(Prepared {
        bytes: drop_files(paths.iter().map(Path::new)),
        _sources: guard,
    })
}

pub(crate) fn desktop(paths: &[String]) -> Result<Prepared, String> {
    let paths = super::selection(paths)?;
    Ok(Prepared {
        bytes: drop_files(paths),
        _sources: Default::default(),
    })
}

// OLE runs on the owning window's STA and pumps messages. A drop on a
// different FileSkiff window must still work, even on the same UI thread.
thread_local! {
    static SOURCE: Cell<isize> = const { Cell::new(0) };
}

struct SourceGuard;
impl Drop for SourceGuard {
    fn drop(&mut self) {
        SOURCE.set(0);
    }
}
pub(crate) fn active() -> bool {
    SOURCE.get() != 0
}
pub(crate) fn is_source(hwnd: isize) -> bool {
    hwnd != 0 && SOURCE.get() == hwnd
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Inside,
    Overlay,
    OtherWindow,
    External,
    Unknown,
}

fn classify(own: bool, owned_popup: bool, style: u32) -> Hit {
    // A layered window may be a perfectly valid receiver. Ignore only
    // click-through layers and our own non-activating owned popups.
    let pass_through = WS_EX_LAYERED | WS_EX_TRANSPARENT;
    if style & pass_through == pass_through
        || (own && owned_popup && style & (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) != 0)
    {
        Hit::Overlay
    } else if own {
        Hit::OtherWindow
    } else {
        Hit::External
    }
}

// Resolve the visible top-level window, not the destination of captured
// mouse messages. Desktop canvases may themselves be children of Explorer.
fn window_hit(source: RawWindow, pt: POINT) -> Hit {
    unsafe {
        if source.is_null() {
            return Hit::Unknown;
        }
        let under = WindowFromPoint(pt);
        if under.is_null() {
            return Hit::Unknown;
        }
        if under == source {
            return Hit::Inside;
        }
        let target = GetAncestor(under, GA_ROOT);
        let origin = GetAncestor(source, GA_ROOT);
        if origin.is_null() || target.is_null() {
            return Hit::Unknown;
        }
        if origin == target {
            return Hit::Inside;
        }
        let mut pid = 0;
        if GetWindowThreadProcessId(target, &mut pid) == 0 || pid == 0 {
            return Hit::Unknown;
        }
        let own = pid == std::process::id();
        classify(
            own,
            own && GetAncestor(target, GA_ROOTOWNER) == origin,
            GetWindowLongPtrW(target, GWL_EXSTYLE) as u32,
        )
    }
}

pub(crate) fn outside(source: isize, outside_client: bool) -> bool {
    // Keep both calls in the source thread's DPI context. Never interpret
    // the captured WM_MOUSEMOVE's logical coordinates as screen pixels.
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return outside_client;
    }
    match window_hit(source as _, pt) {
        Hit::Inside | Hit::Overlay => false,
        Hit::OtherWindow | Hit::External => true,
        Hit::Unknown => outside_client,
    }
}

// Check the queued release itself, even if no mouse move started validation.
// A quick release over a covering window must never hit a folder behind it.
pub(crate) fn drop_here(source: isize, x: i32, y: i32) -> bool {
    let mut pt = POINT { x, y };
    source != 0
        && unsafe { ClientToScreen(source as _, &mut pt) } != 0
        && window_hit(source as _, pt) == Hit::Inside
}

// Capture is thread-local. Check it on the owner thread before and after
// asynchronous validation, never from a background worker.
pub(crate) fn held(source: isize) -> bool {
    unsafe { source != 0 && GetCapture() == source as RawWindow && pressed() }
}
fn pressed() -> bool {
    unsafe {
        let primary = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        GetAsyncKeyState(primary as i32) < 0 && GetAsyncKeyState(VK_ESCAPE as i32) >= 0
    }
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

fn data_object(bytes: &[u8]) -> Result<IDataObject, String> {
    // Absolute Unicode DROPFILES supports different source drives and folders.
    let object: IDataObject = unsafe { SHCreateDataObject(None, None, None::<&IDataObject>) }
        .map_err(|e| e.to_string())?;
    let block = GlobalBlock::new(bytes)?;
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 {
            hGlobal: HGLOBAL(block.0),
        },
        ..Default::default()
    };
    unsafe { object.SetData(&format(), &medium, true) }.map_err(|e| e.to_string())?;
    std::mem::forget(block); // SetData with fRelease takes ownership on success.
    Ok(object)
}

impl Prepared {
    /// Call on the original OLE-initialized thread, outside any borrowed
    /// GPUI window or entity. Never re-create a mouse press on late delivery.
    pub(crate) fn start(self, hwnd: isize) -> Result<(), String> {
        self.start_with(hwnd, || {}).map(drop)
    }
    // Dismiss a transient source only after the data object is ready and
    // capture has been released. Keep the HWND alive until OLE returns.
    pub(crate) fn start_with(
        self,
        hwnd: isize,
        before_drag: impl FnOnce(),
    ) -> Result<bool, String> {
        if active() || !held(hwnd) {
            return Ok(false);
        }
        let object = data_object(&self.bytes)?;
        if !held(hwnd) {
            return Ok(false);
        }
        SOURCE.set(hwnd);
        let _guard = SourceGuard;
        // Another application may have become foreground during the drag.
        // Ownership of the captured gesture, not focus, authorizes handoff.
        if unsafe { ReleaseCapture() } == 0 || !pressed() {
            return Ok(false);
        }
        before_drag();
        if !pressed() {
            return Ok(false);
        }
        unsafe {
            SHDoDragDrop(
                Some(HWND(hwnd as _)),
                &object,
                None::<&IDropSource>,
                DROPEFFECT_COPY,
            )
        }
        .map(|effect| effect.0 != 0)
        .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use windows::Win32::{
        System::Ole::{OleInitialize, OleUninitialize, ReleaseStgMedium},
        UI::Shell::{DragQueryFileW, HDROP},
    };

    #[test]
    fn receivers_are_classified_by_window_not_just_process_or_bounds() {
        assert_eq!(classify(true, false, 0), Hit::OtherWindow);
        assert_eq!(classify(true, true, WS_EX_TOOLWINDOW), Hit::Overlay);
        assert_eq!(
            classify(false, false, WS_EX_LAYERED | WS_EX_NOACTIVATE),
            Hit::External
        );
        assert_eq!(
            classify(false, false, WS_EX_LAYERED | WS_EX_TRANSPARENT),
            Hit::Overlay
        );
        assert_eq!(classify(false, false, 0), Hit::External);
        assert!(!drop_here(0, -2400, 500));
    }

    #[test]
    fn desktop_export_yields_one_unicode_drop_and_rejects_an_expired_gesture() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("项目 🌊");
        let note = root.path().join("样本 01, 二.txt");
        let nested = dir.join("原始文件.txt");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(&note, "note").unwrap();
        std::fs::write(&nested, "folder contents").unwrap();
        let names = [
            note.to_string_lossy().into_owned(),
            dir.to_string_lossy().into_owned(),
        ];
        let payload = desktop(&names).unwrap();
        unsafe {
            OleInitialize(None).unwrap();
            let object = data_object(&payload.bytes).unwrap();
            let mut medium = object.GetData(&format()).unwrap();
            let handle = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(handle, u32::MAX, None);
            let received: Vec<_> = (0..count)
                .map(|i| {
                    let mut path = vec![0; DragQueryFileW(handle, i, None) as usize + 1];
                    let len = DragQueryFileW(handle, i, Some(&mut path)) as usize;
                    String::from_utf16(&path[..len]).unwrap()
                })
                .collect();
            ReleaseStgMedium(&mut medium);
            drop(object);
            OleUninitialize();
            assert_eq!(received, names);
        }
        // A late preparation message must not start OLE or dismiss a fresh
        // popup after a previous gesture lost capture.
        assert!(
            !payload
                .start_with(0, || panic!("no active capture"))
                .unwrap()
        );
        assert!(!active());
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "note");
        assert_eq!(std::fs::read_to_string(&nested).unwrap(), "folder contents");
        std::fs::remove_file(note).unwrap();
        assert!(desktop(&names).is_err());
    }
    #[test]
    fn shell_receives_unicode_paths_across_directories_and_never_a_replacement() {
        let _shelf = shelf::fixture();
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("nested");
        std::fs::create_dir(&nested).unwrap();
        let files = [root.path().join("样本 🗂️.txt"), nested.join("样本 🗂️.txt")];
        for file in &files {
            std::fs::write(file, "sample").unwrap();
        }
        let snapshot = shelf::request(&json!({"action":"add", "paths":files})).unwrap();
        let items = &snapshot["items"];
        let ticket = json!({"revision":snapshot["revision"],"ids":[items[0]["id"],items[1]["id"]]});
        let mut args = json!({"paths":[items[0]["path"],items[1]["path"]]});
        assert!(prepare(&args).is_err());
        args["shelf"] = ticket;
        {
            let prepared = prepare(&args).unwrap();
            unsafe {
                OleInitialize(None).unwrap();
                let obj = data_object(&prepared.bytes).unwrap();
                let mut medium = obj.GetData(&format()).unwrap();
                let drop = HDROP(medium.u.hGlobal.0);
                assert_eq!(DragQueryFileW(drop, u32::MAX, None), 2);
                for i in 0..2 {
                    let mut buf = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                    let n = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                    assert_eq!(
                        String::from_utf16(&buf[..n]).unwrap(),
                        args["paths"][i as usize]
                    );
                }
                ReleaseStgMedium(&mut medium);
                std::mem::drop(obj);
                OleUninitialize();
            }
            assert!(std::fs::remove_file(&files[0]).is_err());
        }
        std::fs::write(&files[0], "changed after collection").unwrap();
        assert!(prepare(&args).is_err());
        assert_eq!(std::fs::read_to_string(&files[1]).unwrap(), "sample");
    }
}
