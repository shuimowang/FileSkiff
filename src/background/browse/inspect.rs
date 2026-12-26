//! Read only one new Explorer frame through the documented Shell automation
//! interfaces. Virtual namespace locations are not filesystem paths.
use super::{Target, sole_view};
use std::{ffi::c_void, path::PathBuf};
use windows::{
    Win32::{
        System::{
            Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree, IServiceProvider},
            Variant::VARIANT,
        },
        UI::Shell::{
            IFolderView2, IPersistFolder2, IShellBrowser, IShellItem, IShellWindows, IWebBrowser2,
            IWebBrowserApp, SHCreateItemFromIDList, SID_STopLevelBrowser,
            SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SVGIO_SELECTION, ShellWindows,
        },
    },
    core::{Interface, PWSTR},
};

fn owned(s: PWSTR) -> Option<String> {
    if s.is_null() {
        return None;
    }
    unsafe {
        let s1 = s.to_string().ok();
        CoTaskMemFree(Some(s.0.cast::<c_void>()));
        s1.filter(|x| !x.is_empty())
    }
}

fn local_path(item: &IShellItem) -> Option<PathBuf> {
    let path = owned(unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?)?;
    let b = path.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1..3] == *b":\\" {
        Some(PathBuf::from(path))
    } else {
        None
    }
}

fn home_name(s: &str) -> bool {
    // Parsing names, not localized window titles. Nothing is registered here.
    [
        "::{679F85CB-0220-4080-B29B-5540CC05AAB6}",
        "::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}",
        "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
    ]
    .iter()
    .any(|v| s.eq_ignore_ascii_case(v))
}

pub(super) fn connect() -> Option<IShellWindows> {
    unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).ok() }
}

// Enumerate handles only. If the inventory changes mid-read, protect all
// existing frames, including hidden ones.
pub(super) fn registered(shell: &IShellWindows) -> Option<Vec<isize>> {
    unsafe {
        let count = shell.Count().ok()?;
        if !(0..=128).contains(&count) {
            return None;
        }
        let mut result = Vec::with_capacity(count as usize);
        for index in 0..count {
            let browser = shell
                .Item(&VARIANT::from(index))
                .ok()?
                .cast::<IWebBrowserApp>()
                .ok()?;
            result.push(browser.HWND().ok()?.0);
        }
        (shell.Count().ok()? == count).then_some(result)
    }
}

// Keep the actual tab/view identity through the handoff. A caller may
// navigate again or add a tab while FileSkiff is loading.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Snapshot {
    pub(super) view: isize,
    pub(super) target: Target,
}

pub(super) fn current(shell: &IShellWindows, frame: isize) -> Option<(Snapshot, IWebBrowser2)> {
    unsafe {
        let count = shell.Count().ok()?;
        if !(1..=128).contains(&count) {
            return None;
        }
        let mut candidate = None;
        for index in 0..count {
            let disp = shell.Item(&VARIANT::from(index)).ok()?;
            // The list can also contain transient reveal views (including
            // our own). Require Explorer's richer interface only for the
            // candidate. Still reject unknown, duplicate or changing frames.
            let browser = disp.cast::<IWebBrowserApp>().ok()?;
            if browser.HWND().ok()?.0 != frame {
                continue;
            }
            if candidate.is_some() {
                return None;
            }
            candidate = Some(browser.cast::<IWebBrowser2>().ok()?);
        }
        let browser = candidate?;
        if shell.Count().ok()? != count || browser.Busy().ok()?.as_bool() {
            return None;
        }
        let sp = browser.cast::<IServiceProvider>().ok()?;
        let sb: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
        let view = sb.QueryActiveShellView().ok()?;
        let child = view.GetWindow().ok()?.0 as isize;
        if !sole_view(frame, child) {
            return None;
        }
        let list = view.cast::<IFolderView2>().ok()?;
        let folder: IPersistFolder2 = list.GetFolder().ok()?;
        let pidl = folder.GetCurFolder().ok()?;
        if pidl.is_null() {
            return None;
        }
        let object = SHCreateItemFromIDList::<IShellItem>(pidl);
        CoTaskMemFree(Some(pidl.cast()));
        let item = object.ok()?;
        let count = list.ItemCount(SVGIO_SELECTION).ok()?;
        if !(0..=2048).contains(&count) {
            return None;
        }
        let target = if let Some(path) = local_path(&item) {
            let mut selection = Vec::with_capacity(count as usize);
            if count > 0 {
                let items = list.GetSelection(false).ok()?;
                if items.GetCount().ok()? != count as u32 {
                    return None;
                }
                for i in 0..count {
                    let entry = local_path(&items.GetItemAt(i as u32).ok()?)?;
                    if !crate::index::same_path(entry.parent()?, &path) {
                        return None;
                    }
                    selection.push(entry);
                }
                selection.sort();
                selection.dedup();
                if selection.len() != count as usize {
                    return None;
                }
            }
            Target::Folder(path, selection)
        } else if count == 0
            && home_name(&owned(
                item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING).ok()?,
            )?)
        {
            Target::Home
        } else {
            return None;
        };
        Some((
            Snapshot {
                view: child,
                target,
            },
            browser,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::home_name;
    #[test]
    fn only_supported_top_level_launch_locations() {
        assert!(home_name("::{20d04fe0-3aea-1069-a2d8-08002b30309d}"));
        assert!(home_name("::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"));
        assert!(!home_name("::{645FF040-5081-101B-9F08-00AA002F954E}"));
        assert!(!home_name("Home"));
        assert!(!home_name("C:\\Home"));
        assert!(!home_name(
            "::{20d04fe0-3aea-1069-a2d8-08002b30309d}\\network"
        ));
    }
}
