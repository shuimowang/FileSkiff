//! One-shot, out-of-process receiver for FileSkiff's own multi-select verbs.
//! Shell supplies an IShellItemArray. Textual parameters are never a source
//! of paths or commands. All COM objects stay on the creating STA.
use std::{
    cell::Cell,
    ffi::c_void,
    path::{Component, Path, Prefix},
    ptr::null_mut,
    rc::Rc,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            CLASS_E_NOAGGREGATION, E_ABORT, E_INVALIDARG, E_NOINTERFACE, E_POINTER, E_UNEXPECTED,
            POINT, WAIT_FAILED, WAIT_TIMEOUT,
        },
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject, CoTaskMemFree,
                CoUninitialize, IClassFactory, IClassFactory_Impl, REGCLS_SINGLEUSE,
            },
            SystemServices::SFGAO_FILESYSTEM,
        },
        UI::{
            Shell::{
                IExecuteCommand, IExecuteCommand_Impl, IObjectWithSelection,
                IObjectWithSelection_Impl, IShellItemArray, SIATTRIBFLAGS_AND, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
                PeekMessageW, QS_ALLINPUT, WM_QUIT,
            },
        },
    },
    core::{BOOL, Error, GUID, IUnknown, Interface, PCWSTR, Ref, Result as ComResult, implement},
};

// Private class IDs, one per verb. The action is fixed by the server
// registration, independent of any SetParameters/SetDirectory contents.
fn class(action: &str) -> Option<GUID> {
    let id = match action {
        "split" => 0x34e93987_6cc4_4356_ad95_afdbf03a5d47,
        "zip" => 0x92752c9c_99d0_4b87_904b_862fc2885a19,
        "7z" => 0x9a4f275b_043f_4054_b203_d363a4918f06,
        "rename" => 0x33cf10b0_034a_43db_b159_521de5e56e34,
        "shelf" => 0xb6ee64e7_934f_49b0_a746_bc1b757dcf64,
        "transfer" => 0xfb300714_87ec_406f_bcf3_2a2d1ad63597,
        "locate" => 0x0c570946_711f_47aa_89b7_a336db32421c,
        _ => return None,
    };
    Some(GUID::from_u128(id))
}

pub(super) fn clsid(action: &str) -> Option<String> {
    class(action).map(|id| format!("{{{id:?}}}"))
}

#[derive(Default)]
struct Delivery {
    submitted: Cell<bool>,
    released: Cell<bool>,
    items: Cell<Option<IShellItemArray>>,
}

#[implement(IClassFactory, Agile = false)]
struct Factory {
    delivery: Rc<Delivery>,
}

#[allow(non_snake_case)]
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<'_, IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> ComResult<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { out.write(null_mut()) };
        if !outer.is_null() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        if self.delivery.submitted.get() {
            return Err(E_UNEXPECTED.into());
        }
        let requested = unsafe { *iid };
        if requested != IUnknown::IID
            && requested != IExecuteCommand::IID
            && requested != IObjectWithSelection::IID
        {
            return Err(E_NOINTERFACE.into());
        }
        let command: IExecuteCommand = Command {
            delivery: self.delivery.clone(),
            selection: Cell::new(None),
        }
        .into();
        unsafe { command.query(iid, out).ok() }
    }
    fn LockServer(&self, _: BOOL) -> ComResult<()> {
        Ok(())
    }
}

#[implement(IExecuteCommand, IObjectWithSelection, Agile = false)]
struct Command {
    delivery: Rc<Delivery>,
    selection: Cell<Option<IShellItemArray>>,
}

impl Drop for Command {
    fn drop(&mut self) {
        self.delivery.released.set(true);
    }
}

#[allow(non_snake_case)]
impl IObjectWithSelection_Impl for Command_Impl {
    fn SetSelection(&self, items: Ref<'_, IShellItemArray>) -> ComResult<()> {
        if self.delivery.submitted.get() {
            return Err(E_UNEXPECTED.into());
        }
        self.selection.set(items.cloned());
        Ok(())
    }
    fn GetSelection(&self, iid: *const GUID, out: *mut *mut c_void) -> ComResult<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { out.write(null_mut()) };
        let items = self.selection.take().ok_or(E_UNEXPECTED)?;
        self.selection.set(Some(items.clone()));
        unsafe { items.query(iid, out).ok() }
    }
}

#[allow(non_snake_case)]
impl IExecuteCommand_Impl for Command_Impl {
    fn SetKeyState(&self, _: u32) -> ComResult<()> {
        Ok(())
    }
    fn SetParameters(&self, _: &PCWSTR) -> ComResult<()> {
        Ok(())
    }
    fn SetPosition(&self, _: &POINT) -> ComResult<()> {
        Ok(())
    }
    fn SetShowWindow(&self, _: i32) -> ComResult<()> {
        Ok(())
    }
    fn SetNoShowUI(&self, _: BOOL) -> ComResult<()> {
        Ok(())
    }
    fn SetDirectory(&self, _: &PCWSTR) -> ComResult<()> {
        Ok(())
    }
    fn Execute(&self) -> ComResult<()> {
        if self.delivery.submitted.get() {
            return Err(E_UNEXPECTED.into());
        }
        let selection = self.selection.take().ok_or(E_INVALIDARG)?;
        self.delivery.submitted.set(true);
        self.delivery.items.set(Some(selection));
        // Return to Explorer now. The STA pump takes the retained selection
        // after this method returns, before any FileSkiff IPC or file work.
        Ok(())
    }
}

fn valid_path(value: &str) -> bool {
    let path = Path::new(value);
    if !path.is_absolute() || value.contains(['\0', '"']) {
        return false;
    }
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    matches!(
        prefix.kind(),
        Prefix::Disk(_) | Prefix::UNC(..) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..)
    ) && parts.all(|part| !matches!(part, Component::ParentDir))
}

fn paths(items: &IShellItemArray) -> ComResult<Vec<String>> {
    let count = unsafe { items.GetCount() }?;
    if !(1..=20_000).contains(&count) {
        return Err(E_INVALIDARG.into());
    }
    if !unsafe { items.GetAttributes(SIATTRIBFLAGS_AND, SFGAO_FILESYSTEM) }?
        .contains(SFGAO_FILESYSTEM)
    {
        return Err(E_INVALIDARG.into());
    }
    let mut result = Vec::with_capacity(count as usize);
    let mut bytes = 0;
    for i in 0..count {
        let raw = unsafe { items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH) }?;
        if raw.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let path = unsafe { raw.to_string() };
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        let path = path.map_err(|_| Error::from_hresult(E_INVALIDARG))?;
        bytes += path.len();
        if bytes > crate::automation::LIMIT || !valid_path(&path) {
            return Err(E_INVALIDARG.into());
        }
        result.push(path);
    }
    Ok(result)
}

fn wait_for_selection(delivery: &Delivery, timeout: Duration) -> ComResult<IShellItemArray> {
    let deadline = Instant::now() + timeout;
    let mut msg = MSG::default();
    loop {
        // PeekMessage also processes nonqueued incoming COM calls. Always
        // check the payload again before waiting for the next message.
        let posted = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool();
        if posted {
            if msg.message == WM_QUIT {
                return Err(E_ABORT.into());
            }
            unsafe { DispatchMessageW(&msg) };
        }
        if let Some(array) = delivery.items.take() {
            return Ok(array);
        }
        if delivery.released.get() {
            return Err(E_ABORT.into());
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(E_ABORT.into());
        };
        if !posted {
            let ms = remaining.as_millis().clamp(1, u32::MAX as u128 - 1) as u32;
            let status =
                unsafe { MsgWaitForMultipleObjectsEx(None, ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
            if status == WAIT_TIMEOUT || status == WAIT_FAILED {
                return Err(E_ABORT.into());
            }
        }
    }
}

pub(super) fn receive(id: GUID) -> ComResult<Vec<String>> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    let _apartment = Apartment;
    let delivery = Rc::new(Delivery::default());
    let factory: IClassFactory = Factory {
        delivery: delivery.clone(),
    }
    .into();
    let cookie =
        unsafe { CoRegisterClassObject(&id, &factory, CLSCTX_LOCAL_SERVER, REGCLS_SINGLEUSE) }?;
    let selection = wait_for_selection(&delivery, Duration::from_secs(15));
    let _ = unsafe { CoRevokeClassObject(cookie) };
    paths(&selection?)
}

fn request(args: &[String]) -> Option<(&str, GUID)> {
    let [action, embedding] = args else {
        return None;
    };
    if !embedding.eq_ignore_ascii_case("-Embedding") {
        return None;
    }
    Some((action, class(action)?))
}

pub(crate) fn run(args: Vec<String>) -> Result<(), String> {
    let error = || Error::from_hresult(E_INVALIDARG).to_string();
    let (action, id) = request(&args).ok_or_else(error)?;
    if !crate::window_context::ordinary_client() {
        return Err(error());
    }
    let files = match receive(id) {
        Ok(paths) => paths,
        // Explorer can abandon an activation without ever calling Execute.
        // A timed-out or cancelled host must not leave an error dialog behind.
        Err(error) if error.code() == E_ABORT => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    super::run_selection(action, files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::Shell::{
        Common::ITEMIDLIST, SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
    };

    #[test]
    fn distinct_private_classes_and_strict_argument_list() {
        let mut ids = std::collections::HashSet::new();
        for verb in [
            "split", "zip", "7z", "rename", "shelf", "transfer", "locate",
        ] {
            let id = clsid(verb).unwrap();
            assert!(id.starts_with('{') && id.ends_with('}') && id.len() == 38);
            assert!(ids.insert(id));
            assert!(request(&[verb.into(), "-Embedding".into()]).is_some());
        }
        assert!(request(&["open".into(), "-Embedding".into()]).is_none());
        assert!(request(&["zip".into()]).is_none());
        assert!(request(&["split".into(), "-Embedding".into(), "other".into()]).is_none());
        for bad in [
            "",
            "shell:desktop",
            "relative.txt",
            r"C:\data\..\item",
            r"\\.\PhysicalDrive0",
        ] {
            assert!(!valid_path(bad));
        }
        assert!(valid_path(r"C:\例 子\一,二.txt"));
        assert!(valid_path(r"\\share\directory\item"));
    }

    struct Pidl(*mut ITEMIDLIST);
    impl Drop for Pidl {
        fn drop(&mut self) {
            unsafe { CoTaskMemFree(Some(self.0.cast())) };
        }
    }
    fn selection(paths: &[String]) -> IShellItemArray {
        let refs: Vec<_> = paths
            .iter()
            .map(|path| {
                let mut id = null_mut();
                let wide = crate::user_registry::wide(path);
                unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut id, 0, None) }
                    .unwrap();
                Pidl(id)
            })
            .collect();
        let ids: Vec<_> = refs.iter().map(|id| id.0.cast_const()).collect();
        unsafe { SHCreateShellItemArrayFromIDLists(&ids) }.unwrap()
    }

    // Exercise the real implementation via its COM vtables without registering
    // any classes or touching a user's Explorer configuration.
    #[test]
    fn accepts_one_whole_selection_and_ignores_parameter_text() {
        std::thread::spawn(|| {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .unwrap();
            {
                let root = tempfile::tempdir().unwrap();
                let file = root.path().join("一 A,😊.txt");
                let dir = root.path().join("文件夹");
                std::fs::write(&file, b"test").unwrap();
                std::fs::create_dir(&dir).unwrap();
                let expected = vec![file.display().to_string(), dir.display().to_string()];
                let array = selection(&expected);
                let delivery = Rc::new(Delivery::default());
                let factory: IClassFactory = Factory {
                    delivery: delivery.clone(),
                }
                .into();
                let command: IExecuteCommand = unsafe { factory.CreateInstance(None) }.unwrap();
                let target = command.cast::<IObjectWithSelection>().unwrap();
                unsafe {
                    command.SetParameters(windows::core::w!("--other")).unwrap();
                    assert!(command.Execute().is_err());
                    target.SetSelection(&array).unwrap();
                    let observed: IShellItemArray = target.GetSelection().unwrap();
                    assert_eq!(observed.GetCount().unwrap(), 2);
                    command.Execute().unwrap();
                    assert!(command.Execute().is_err());
                    assert!(target.SetSelection(&array).is_err());
                }
                let got = wait_for_selection(&delivery, Duration::from_secs(1)).unwrap();
                let actual = paths(&got).unwrap();
                assert_eq!(actual.len(), expected.len());
                for (a, e) in actual.iter().zip(&expected) {
                    assert!(crate::index::same_path(Path::new(a), Path::new(e)));
                }
                assert!(wait_for_selection(&delivery, Duration::from_millis(10)).is_err());
            }
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
}
