//! Hand a shelf gesture off to Windows without touching the system clipboard.
use super::{GlobalBlock, drop_files};
use crate::{i18n::t, shelf};
use serde_json::{Value, json};
use std::{cell::Cell, path::Path};
use windows::Win32::{
    Foundation::{HGLOBAL, HWND},
    System::{
        Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL},
        Ole::{CF_HDROP, DROPEFFECT_COPY, IDropSource},
    },
    UI::Shell::{SHCreateDataObject, SHDoDragDrop},
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON},
    WindowsAndMessaging::{GetForegroundWindow, GetSystemMetrics, SM_SWAPBUTTON},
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

// Wry can receive a drop back into this same window while SHDoDragDrop pumps
// messages. Mark the source so a self-drop cannot enqueue the shelf again.
thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn active() -> bool {
    ACTIVE.get()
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
    pub(crate) fn start(self, hwnd: windows_sys::Win32::Foundation::HWND) -> Result<Value, String> {
        // Validation runs asynchronously. Never start OLE after the gesture ends.
        let primary = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        let owner = unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::GetAncestor(
                hwnd,
                windows_sys::Win32::UI::WindowsAndMessaging::GA_ROOT,
            )
        };
        if active()
            || owner.is_null()
            || unsafe { GetForegroundWindow() } != owner
            || unsafe { GetAsyncKeyState(primary as i32) } >= 0
            || unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } < 0
        {
            return Ok(json!({"dropped":false}));
        }
        let object = data_object(&self.bytes)?;
        // Tao initialized OLE on this UI thread for the native drop target.
        // Use Shell's default IDropSource for its Esc and button-release handling.
        ACTIVE.set(true);
        let result = unsafe {
            SHDoDragDrop(
                Some(HWND(hwnd)),
                &object,
                None::<&IDropSource>,
                DROPEFFECT_COPY,
            )
        };
        ACTIVE.set(false);
        let effect = result.map_err(|e| e.to_string())?;
        Ok(json!({"dropped":effect == DROPEFFECT_COPY}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::{
        System::Ole::{OleInitialize, OleUninitialize, ReleaseStgMedium},
        UI::Shell::{DragQueryFileW, HDROP},
    };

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
