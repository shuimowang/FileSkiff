//! The transparent desktop canvas is a sibling of the Wry window, so it
//! needs its own drop target. OLE owns the data object on this STA. Only
//! values (client coordinates, paths, modifiers) cross into the UI queue.
use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    path::{Component, Path, Prefix},
    rc::Rc,
};
use windows::{
    Win32::{
        Foundation::{HWND, POINT, POINTL, S_OK},
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL},
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget,
                IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop,
                ReleaseStgMedium, RevokeDragDrop,
            },
            SystemServices::{MK_CONTROL, MK_SHIFT, MODIFIERKEYS_FLAGS},
        },
        UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP},
    },
    core::{Ref, Result, implement},
};
use windows_sys::Win32::Foundation::HWND as RawWindow;

#[cfg(test)]
mod tests;

type Handler = Rc<dyn Fn(Value)>;
thread_local! {
    static HANDLER:RefCell<Option<Handler>> = const { RefCell::new(None) };
    static REGISTERED:Cell<RawWindow> = const { Cell::new(std::ptr::null_mut()) };
}

// The desktop has a single transparent surface on the window thread.
// Balance OleInitialize separately: Tao drag/drop is disabled on the host.
pub(super) fn attach(hwnd: RawWindow, callback: impl Fn(Value) + 'static) {
    HANDLER.with(|slot| *slot.borrow_mut() = Some(Rc::new(callback)));
    let hwnd = HWND(hwnd);
    unsafe {
        if OleInitialize(None).is_ok() {
            let target: IDropTarget = Target::new(hwnd).into();
            if RegisterDragDrop(hwnd, &target).is_ok() {
                REGISTERED.set(hwnd.0);
                return;
            }
            OleUninitialize();
        }
        // Older hosts can still receive a file drop, without hover updates.
        DragAcceptFiles(hwnd, true);
    }
}

pub(super) fn detach(hwnd: RawWindow) {
    if HANDLER.with(|slot| slot.borrow_mut().take()).is_none() {
        return;
    }
    unsafe {
        if REGISTERED.replace(std::ptr::null_mut()) == hwnd {
            let _ = RevokeDragDrop(HWND(hwnd));
            OleUninitialize();
        } else {
            DragAcceptFiles(HWND(hwnd), false);
        }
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

fn file_path(name: &str) -> bool {
    let path = Path::new(name);
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return false;
    };
    matches!(
        prefix.kind(),
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..)
    ) && path.is_absolute()
        && path.file_name().is_some()
        && !components.any(|c| c == Component::ParentDir)
        && !name.contains('\0')
}

// Reject the entire batch if it cannot be represented. Silently moving
// only the first 500 paths of a larger selection would lose user intent.
unsafe fn paths(drop: HDROP) -> Option<Vec<Value>> {
    if drop.0.is_null() {
        return None;
    }
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    if !(1..=500).contains(&count) {
        return None;
    }
    let mut items = Vec::with_capacity(count as usize);
    let mut budget = 1024 * 1024usize;
    for i in 0..count {
        let len = unsafe { DragQueryFileW(drop, i, None) };
        if !(1..=32767).contains(&len) {
            return None;
        }
        let mut buf = vec![0; len as usize + 1];
        if unsafe { DragQueryFileW(drop, i, Some(&mut buf)) } != len {
            return None;
        }
        let path = String::from_utf16(&buf[..len as usize]).ok()?;
        if !file_path(&path) {
            return None;
        }
        budget = budget.checked_sub(path.len())?;
        items.push(json!({"path":path}));
    }
    Some(items)
}

fn take_files(data: &IDataObject) -> Option<Vec<Value>> {
    // A CF_HDROP from GetData is a borrowed handle. ReleaseStgMedium
    // honors custom IUnknown ownership and must not be paired with DragFinish.
    unsafe {
        let mut medium = data.GetData(&format()).ok()?;
        let result = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            paths(HDROP(medium.u.hGlobal.0))
        } else {
            None
        };
        ReleaseStgMedium(&mut medium);
        result
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Hit {
    x: i32,
    y: i32,
    ctrl: bool,
    shift: bool,
}
impl Hit {
    fn from_screen(hwnd: HWND, pt: &POINTL, keys: MODIFIERKEYS_FLAGS) -> Option<Self> {
        let mut pos = POINT { x: pt.x, y: pt.y };
        if !unsafe { ScreenToClient(hwnd, &mut pos) }.as_bool() {
            return None;
        }
        Some(Self {
            x: pos.x,
            y: pos.y,
            ctrl: keys.contains(MK_CONTROL),
            shift: keys.contains(MK_SHIFT),
        })
    }
    fn emit(self, phase: &str, items: Vec<Value>) -> bool {
        let Some(handler) = HANDLER.with(|slot| slot.borrow().clone()) else {
            return false;
        };
        handler(
            json!({"phase":phase,"x":self.x,"y":self.y,"ctrlKey":self.ctrl,"shiftKey":self.shift,"items":items}),
        );
        true
    }
}

// WM_DROPFILES transfers ownership of its handle to this window, unlike OLE.
pub(super) unsafe fn legacy(key: usize, modifiers: usize) {
    let drop = HDROP(key as _);
    if drop.0.is_null() {
        return;
    }
    let mut pt = POINT::default();
    let result = unsafe {
        let result = if !crate::files::drag::active() && DragQueryPoint(drop, &mut pt).as_bool() {
            paths(drop)
        } else {
            None
        };
        DragFinish(drop);
        result
    };
    if let Some(items) = result {
        Hit {
            x: pt.x,
            y: pt.y,
            ctrl: modifiers & super::CTRL != 0,
            shift: modifiers & super::SHIFT != 0,
        }
        .emit("drop", items);
    }
}

#[implement(IDropTarget)]
struct Target {
    hwnd: HWND,
    hover: Cell<Option<Hit>>,
}

impl Target {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            hover: Cell::new(None),
        }
    }

    fn leave(&self) {
        if let Some(hit) = self.hover.take() {
            hit.emit("leave", vec![]);
        }
    }

    fn over(&self, keys: MODIFIERKEYS_FLAGS, point: &POINTL, effect: &mut DROPEFFECT) {
        let Some(hit) = Hit::from_screen(self.hwnd, point, keys) else {
            self.leave();
            return;
        };
        if self.hover.get() != Some(hit) {
            if !hit.emit("over", vec![]) {
                self.leave();
                return;
            }
            self.hover.set(Some(hit));
        }
        *effect = DROPEFFECT_COPY;
    }
}

#[allow(non_snake_case)]
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.leave();
        let Some(effect) = (unsafe { effect.as_mut() }) else {
            return Ok(());
        };
        let copy = effect.contains(DROPEFFECT_COPY);
        *effect = DROPEFFECT_NONE;
        if copy
            && !crate::files::drag::active()
            && let Some(data) = data.as_ref()
            && unsafe { data.QueryGetData(&format()) } == S_OK
        {
            self.over(keys, point, effect);
        }
        Ok(())
    }
    fn DragOver(
        &self,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let Some(effect) = (unsafe { effect.as_mut() }) else {
            return Ok(());
        };
        *effect = DROPEFFECT_NONE;
        if self.hover.get().is_some() {
            self.over(keys, point, effect);
        }
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        self.leave();
        Ok(())
    }
    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let Some(effect) = (unsafe { effect.as_mut() }) else {
            self.leave();
            return Ok(());
        };
        *effect = DROPEFFECT_NONE;
        let Some(previous) = self.hover.take() else {
            return Ok(());
        };
        if !crate::files::drag::active()
            && let Some(hit) = Hit::from_screen(self.hwnd, point, keys)
            && let Some(items) = data.as_ref().and_then(take_files)
            && hit.emit("drop", items)
        {
            // FileSkiff performs the requested operation itself. Never
            // instruct Explorer to remove the source after an async drop.
            *effect = DROPEFFECT_COPY;
        } else {
            previous.emit("leave", vec![]);
        }
        Ok(())
    }
}
