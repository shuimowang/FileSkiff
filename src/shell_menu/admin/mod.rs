//! Explicit, optional install of the FileSkiff directory verb's local COM
//! server. The machine class has no independent file or directory binding.
//! Only the user's own direct-open verb can opt in. No privileged IPC or
//! filesystem work is performed on behalf of the Shell caller.
mod image;
mod registry;

use super::{direct, notify, selection};
use crate::{i18n::t, window_context};
use serde_json::{Value, json};
use std::{
    io,
    process::{Command, Stdio},
    ptr::null,
};
use windows::{
    Win32::{
        System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance},
        UI::Shell::IExecuteCommand,
    },
    core::GUID,
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0},
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            Threading::{GetExitCodeProcess, WaitForSingleObject},
        },
        UI::{
            Shell::{
                SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
            },
            WindowsAndMessaging::{AllowSetForegroundWindow, SW_SHOWNORMAL},
        },
    },
    w,
};
type Result<T> = std::result::Result<T, String>;
pub(super) const CLASS: &str = "{601387CF-A61D-4036-A125-DEE1457D0CD2}";
const GUID_ID: GUID = GUID::from_u128(0x601387cf_a61d_4036_a125_dee1457d0cd2);
fn conflict() -> String {
    t(
        "无法验证青屿文件夹集成，未覆盖其他程序的设置。",
        "Could not verify the FileSkiff folder integration. No other handler will be overwritten.",
    )
    .to_owned()
}
fn failed() -> String {
    t(
        "无法更新文件夹组件。",
        "Unable to update the folder component.",
    )
    .to_owned()
}
fn timeout() -> String {
    t(
        "文件夹组件未及时响应。",
        "The folder component did not respond in time.",
    )
    .to_owned()
}

fn inspect() -> Result<(bool, bool)> {
    if registry::shadowed()? {
        return Err(conflict());
    }
    let machine = registry::current()?;
    let installed = image::validate()?;
    if machine && !installed {
        return Err(conflict());
    }
    Ok((machine, installed))
}
pub(crate) fn status() -> Result<Value> {
    let Ok((machine, installed)) = inspect() else {
        return Ok(json!({"installed":false,"enabled":false,"conflict":true}));
    };
    let binding = direct::binding()?;
    let this = binding.is_some() && direct::bound_to_self()?;
    let bound = binding.as_ref().is_some_and(|(_, d)| *d);
    let enabled = machine && installed && bound && this;
    Ok(json!({"installed":installed||bound,"enabled":enabled,
        "conflict":binding.is_some()&&!this && (bound||installed)}))
}

// A separate asInvoker copy in Program Files runs under the interactive
// account. Never start the GUI (or anything from HKCU) with an elevated token.
pub(crate) fn serve() -> Result<()> {
    if !window_context::ordinary_client()
        || std::env::current_exe().map_err(|_| conflict())? != image::path()?
        || inspect()? != (true, true)
    {
        return Err(conflict());
    }
    let items = match selection::receive(GUID_ID) {
        Ok(items) => items,
        Err(e) if e.code() == windows::Win32::Foundation::E_ABORT => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    // No arbitrary parameters: a single filesystem directory only. The
    // child handles SelectItem callbacks, which can arrive after Execute.
    let [folder] = items.as_slice() else {
        return Err(conflict());
    };
    let Some((target, true)) = direct::binding()? else {
        return Err(conflict());
    };
    if !std::path::Path::new(folder).is_dir() || target == image::path()? {
        return Err(conflict());
    }
    let child = Command::new(&target)
        .arg("--fileskiff-browse")
        .arg(folder)
        .current_dir(target.parent().ok_or_else(conflict)?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    unsafe {
        AllowSetForegroundWindow(child.id());
    }
    Ok(())
}

// This routine runs only via UAC. It can change the product's private machine
// registration and its protected image. Never consult user verb values here.
pub(crate) fn elevated(enable: bool) -> std::result::Result<(), i32> {
    crate::enhanced::install::identity::installer_user().map_err(|_| 11)?;
    let registered = registry::current().map_err(|_| 12)?;
    if registered && !image::validate().map_err(|_| 13)? {
        return Err(13);
    }
    if enable {
        let new = image::install().map_err(|_| 14)?;
        if registry::set(true).is_err() {
            if new {
                let _ = image::remove();
            }
            return Err(15);
        }
    } else {
        registry::set(false).map_err(|_| 16)?;
        if image::remove().is_err() {
            if registered && image::validate() == Ok(true) {
                let _ = registry::set(true);
            }
            return Err(17);
        }
    }
    Ok(())
}

fn approve(enable: bool, hwnd: isize) -> Result<()> {
    if !window_context::ordinary_client() {
        return Err(conflict());
    }
    let program = std::env::current_exe().map_err(|_| failed())?;
    let path = crate::enhanced::install::identity::wide(&program);
    let dir = crate::enhanced::install::identity::wide(
        &crate::enhanced::install::identity::program_files()?,
    );
    let mut req = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as _,
        hwnd: hwnd as _,
        lpFile: path.as_ptr(),
        lpDirectory: dir.as_ptr(),
        lpVerb: w!("runas"),
        lpParameters: if enable {
            w!("--fileskiff-folder-install")
        } else {
            w!("--fileskiff-folder-remove")
        },
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    let init = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _) };
    let launched = unsafe { ShellExecuteExW(&mut req) };
    let error = io::Error::last_os_error();
    if init >= 0 {
        unsafe { CoUninitialize() }
    }
    if launched == 0 {
        return Err(if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            t(
                "已取消管理员授权。",
                "The administrator approval was cancelled.",
            )
            .to_owned()
        } else {
            error.to_string()
        });
    }
    if req.hProcess.is_null() {
        return Err(failed());
    }
    let mut code = 1;
    let done = unsafe {
        let ok = WaitForSingleObject(req.hProcess, 120_000) == WAIT_OBJECT_0
            && GetExitCodeProcess(req.hProcess, &mut code) != 0;
        CloseHandle(req.hProcess);
        ok
    };
    if !done {
        return Err(timeout());
    }
    if code != 0 {
        return Err(format!("{} ({code})", failed()));
    }
    if inspect()? != (enable, enable) {
        return Err(conflict());
    }
    Ok(())
}

fn probe() -> Result<()> {
    let init = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as _) };
    let result =
        unsafe { CoCreateInstance::<_, IExecuteCommand>(&GUID_ID, None, CLSCTX_LOCAL_SERVER) }
            .map(drop)
            .map_err(|e| format!("{} ({})", failed(), e.code()));
    if init >= 0 {
        unsafe { CoUninitialize() }
    }
    result
}
// Never publish a new folder verb until the protected server is installed
// and Windows has actually activated it. A declined prompt cannot change HKCU.
fn connect(
    authorize: impl FnOnce() -> Result<()>,
    activate: impl FnOnce() -> Result<()>,
    bind: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    authorize()?;
    activate()?;
    bind()
}

pub(crate) fn set_integrated(enable: bool, hwnd: isize) -> Result<Value> {
    if !window_context::ordinary_client() {
        return Err(conflict());
    }
    let current = direct::status()?;
    let bridge = status()?;
    if current["conflict"] != false || bridge["conflict"] != false {
        return Err(conflict());
    }
    let after = if enable {
        if current["enabled"] == true && bridge["enabled"] == true {
            return Ok(current);
        }
        connect(|| approve(true, hwnd), probe, || direct::set(true))?
    } else {
        // Removal restores the previous delegate if UAC is cancelled.
        disconnect(hwnd)?;
        direct::set(false)?
    };
    if after["enabled"] != enable || after["conflict"] != false || status()?["enabled"] != enable {
        return Err(conflict());
    }
    Ok(after)
}

fn disconnect(hwnd: isize) -> Result<()> {
    if !window_context::ordinary_client() {
        return Err(conflict());
    }
    let before = status()?;
    if before["conflict"] == true {
        return Err(conflict());
    }
    if before["installed"] == true {
        let attached = direct::binding()?.is_some_and(|(_, d)| d);
        if attached {
            direct::delegate(false)?;
        }
        if inspect()?.1
            && let Err(e) = approve(false, hwnd)
        {
            if attached && inspect() == Ok((true, true)) {
                let _ = direct::delegate(true);
            }
            return Err(e);
        }
    }
    notify();
    let after = status()?;
    if after["enabled"] != false || after["installed"] != false || after["conflict"] != false {
        return Err(conflict());
    }
    Ok(())
}

pub(crate) fn remove_if_owned() -> Result<()> {
    if !image::path()?.parent().is_some_and(|d| d.exists()) {
        return Ok(());
    }
    if direct::binding()?.is_some() && !direct::bound_to_self()? {
        return Ok(());
    }
    if image::validate() == Ok(true) {
        disconnect(0)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_elevation_and_failed_activation_never_change_folder_opening() {
        let cancelled = connect(|| Err("cancelled".into()), || panic!(), || panic!());
        assert_eq!(cancelled.unwrap_err(), "cancelled");
        let failed = connect(|| Ok(()), || Err("inactive".into()), || panic!());
        assert_eq!(failed.unwrap_err(), "inactive");
        assert_eq!(
            connect(|| Ok(()), || Ok(()), || Ok(json!(true))).unwrap(),
            true
        );
    }

    #[test]
    fn only_our_registered_guid() {
        assert_eq!(format!("{{{GUID_ID:?}}}"), CLASS);
    }
}
