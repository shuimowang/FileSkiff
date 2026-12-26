//! Folder opening from the Windows shell. A reveal uses two calls: open a
//! directory and, after ShellWindows can find its view, select relative PIDLs.
//! The shell-facing client owns this apartment. Never block a GPUI window or
//! an existing FileSkiff instance while the caller is finding the directory.
mod interfaces;

use std::{
    cell::RefCell,
    collections::HashSet,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    rc::Rc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{E_INVALIDARG, E_OUTOFMEMORY, HWND},
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
                IDispatch,
            },
            Variant::{InitVariantFromBuffer, VARIANT},
        },
        UI::Shell::{
            Common::ITEMIDLIST, ILCombine, ILGetSize, ILIsEqual, IShellItem, IShellWindows,
            SHCreateItemFromIDList, SHGetDesktopFolder, SHParseDisplayName, SIGDN_FILESYSPATH,
            SVSI_ENSUREVISIBLE, SVSI_FOCUSED, SVSI_SELECT, SWC_BROWSER, ShellWindows,
        },
    },
    core::{PCWSTR, Result},
};
use windows_sys::{
    Win32::{
        Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::*,
    },
    w,
};

struct Item(*mut ITEMIDLIST);
impl Drop for Item {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.cast())) }
    }
}

fn locations(folder: &Path) -> Vec<Item> {
    let wide = folder
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect::<Vec<_>>();
    let name = PCWSTR(wide.as_ptr());
    let mut result: Vec<Item> = Vec::new();
    // Desktop-relative parsing and parsing a filesystem path can yield
    // different identities, notably under a relocated known folder.
    for desktop in [true, false] {
        let mut id = null_mut();
        let parsed = unsafe {
            if desktop {
                SHGetDesktopFolder().and_then(|root| {
                    root.ParseDisplayName(
                        HWND::default(),
                        None::<&IBindCtx>,
                        name,
                        None,
                        &mut id,
                        null_mut(),
                    )
                })
            } else {
                SHParseDisplayName(name, None::<&IBindCtx>, &mut id, 0, None)
            }
        };
        if parsed.is_ok() && !id.is_null() {
            let item = Item(id);
            if !result
                .iter()
                .any(|other| unsafe { ILIsEqual(other.0, id).as_bool() })
            {
                result.push(item);
            }
        }
    }
    result
}

#[derive(Default)]
struct Batch {
    items: Vec<String>,
    keys: HashSet<String>,
    updated: Option<Instant>,
}
impl Batch {
    fn add(&mut self, folder: &Path, file: &Path) -> Result<()> {
        let Some(parent) = file.parent() else {
            return Err(E_INVALIDARG.into());
        };
        if crate::files::path_key(folder) != crate::files::path_key(parent)
            || file
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || file
                .file_name()
                .is_none_or(|name| name.to_string_lossy().contains([':', '*', '?', '"']))
        {
            return Err(E_INVALIDARG.into());
        }
        let path = file.to_str().ok_or(E_INVALIDARG)?;
        if self.items.len() >= 20_000 {
            return Err(E_INVALIDARG.into());
        }
        if self.keys.insert(crate::files::path_key(file)) {
            self.items.push(path.to_owned());
        }
        self.updated = Some(Instant::now());
        Ok(())
    }
}
struct Selection {
    location: Item,
    path: PathBuf,
    batch: Rc<RefCell<Batch>>,
}
impl Selection {
    // On success the only effect is adding an immediate child of this view.
    // Never run a file, resolve a shortcut, or accept a different directory.
    unsafe fn select(&self, child: *const ITEMIDLIST, flags: u32) -> Result<()> {
        if child.is_null()
            || flags & (SVSI_SELECT.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0) as u32 == 0
        {
            return Ok(());
        }
        let abs = Item(unsafe { ILCombine(Some(self.location.0), Some(child)) });
        if abs.0.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        let shell_item: IShellItem = unsafe { SHCreateItemFromIDList(abs.0) }?;
        let name = unsafe { shell_item.GetDisplayName(SIGDN_FILESYSPATH) }?;
        let path = PathBuf::from(OsString::from_wide(unsafe { name.as_wide() }));
        unsafe { CoTaskMemFree(Some(name.0.cast())) };
        // Do not borrow the batch across a reentrant COM call.
        self.batch.borrow_mut().add(&self.path, &path)
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

// Keep both the tentative and committed registration under one owner, even
// if Register or OnNavigate fails, or the shell returns the same cookie twice.
struct View {
    shell: IShellWindows,
    handle: HWND,
    dispatch: IDispatch,
    cookies: Vec<i32>,
}
impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            for cookie in self.cookies.drain(..).rev() {
                let _ = self.shell.Revoke(cookie);
            }
            DestroyWindow(self.handle.0);
        }
    }
}
impl View {
    fn publish(shell: &IShellWindows, state: Selection) -> Result<Self> {
        unsafe {
            let item = state.location.0;
            let address = InitVariantFromBuffer(item.cast(), ILGetSize(Some(item)))?;
            // A non-activating, windowless-looking view owned only by this
            // request. Neither change nor hide any other process's windows.
            let class = w!("FileSkiff.Directory.View");
            let module = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null());
            let desc = WNDCLASSW {
                lpfnWndProc: Some(DefWindowProcW),
                hInstance: module,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassW(&desc);
            let handle = HWND(CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("FileSkiff"),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            ));
            if handle.0.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            let mut view = Self {
                shell: shell.clone(),
                handle,
                dispatch: interfaces::create(handle, Rc::new(state)),
                cookies: Vec::with_capacity(2),
            };
            let on = 1i32;
            DwmSetWindowAttribute(
                handle.0,
                DWMWA_CLOAK as u32,
                (&raw const on).cast(),
                std::mem::size_of_val(&on) as u32,
            );
            let pending = shell.RegisterPending(
                GetCurrentThreadId() as i32,
                &address,
                &VARIANT::default(),
                SWC_BROWSER,
            )?;
            view.cookies.push(pending);
            let id = shell.Register(&view.dispatch, handle.0 as i32, SWC_BROWSER)?;
            if id != pending {
                view.cookies.push(id);
            }
            shell.OnNavigate(id, &address)?;
            Ok(view)
        }
    }
}

// Drive COM's STA only until all callbacks in this burst have settled. Wait on
// the queue itself so an idle request uses no polling thread or global hook.
fn receive(path: &Path) -> Result<Vec<String>> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
    }
    let _apartment = Apartment;
    let shell: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }?;
    let batch = Rc::new(RefCell::new(Batch::default()));
    let mut views = Vec::new();
    for location in locations(path) {
        let selection = Selection {
            location,
            path: path.to_owned(),
            batch: batch.clone(),
        };
        match View::publish(&shell, selection) {
            Ok(view) => views.push(view),
            Err(error) => eprintln!("FileSkiff: Shell view unavailable ({})", error.code()),
        }
    }
    if views.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    let start = Instant::now();
    let end = start + Duration::from_secs(3);
    let mut msg = MSG::default();
    loop {
        let until = batch
            .borrow()
            .updated
            .map_or(start + Duration::from_millis(175), |t| {
                t + Duration::from_millis(48)
            })
            .min(end);
        let Some(left) = until.checked_duration_since(Instant::now()) else {
            break;
        };
        unsafe {
            MsgWaitForMultipleObjectsEx(
                0,
                null(),
                left.as_millis() as u32 + 1,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            for _ in 0..64 {
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    break;
                }
                if msg.message == WM_QUIT {
                    return Err(E_INVALIDARG.into());
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    drop(views);
    let result = std::mem::take(&mut batch.borrow_mut().items);
    Ok(result)
}

pub(crate) fn run(input: &str) -> i32 {
    let origin = crate::automation::Origin::capture();
    if !Path::new(input).is_absolute() || !crate::window_context::ordinary_client() {
        return 2;
    }
    let Ok(target) = crate::launch::parse(["--open".into(), input.to_owned()]) else {
        return 3;
    };
    let [tab] = target.tabs.as_slice() else {
        return 2;
    };
    if !tab.selection.is_empty() {
        return 2;
    }
    let selected = receive(Path::new(&tab.folder)).unwrap_or_default();
    crate::automation::open_from_shell(tab.folder.clone(), selected, origin)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reveal_collects_only_direct_children_in_callback_order() {
        let root = Path::new(r"D:\下载");
        let mut batch = Batch::default();
        for file in ["两个 空格.lnk", "图片,1.png", "图片,1.png", "程序.exe"] {
            batch.add(root, &root.join(file)).unwrap();
        }
        for invalid in [
            r"D:\其他\a.txt",
            r"D:\下载\子目录\a",
            r"D:\下载\..\a",
            r"D:\下载\a:b",
            r"D:\下载",
        ] {
            assert!(batch.add(root, Path::new(invalid)).is_err());
        }
        assert_eq!(
            batch.items,
            [
                r"D:\下载\两个 空格.lnk",
                r"D:\下载\图片,1.png",
                r"D:\下载\程序.exe"
            ]
        );
    }
}
