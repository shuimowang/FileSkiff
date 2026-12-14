//! Windows shell identity for a GUI launched through a stable intermediary.
//! The caller selects eligible links. Never pin, unpin or edit the Taskband registry.
use crate::{
    files::{identity, path_key},
    profile_cleanup::plain_stream,
};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, symlink_metadata},
    io::{self, Read},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows::{
    Win32::{
        Foundation::{HWND, PROPERTYKEY, RPC_E_CHANGED_MODE},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, IPersistFile, IPersistStream,
                StructuredStorage::{
                    PROPVARIANT, PVCHF_DEFAULT, PropVariantChangeType, PropVariantToString,
                },
            },
            Variant::VT_LPWSTR,
        },
        UI::Shell::{
            IShellLinkW,
            PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
            SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT, SHCNF_PATHW, SHChangeNotify, SHCreateMemStream,
            SLGP_RAWPATH, SetCurrentProcessExplicitAppUserModelID, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_DATA,
    FILE_SHARE_DELETE, FILE_SHARE_READ,
};

pub(crate) const APP_ID: &str = "FileSkiff.Desktop";

// System.AppUserModel property keys from propkey.h. Keep the shell dependency
// independent of the otherwise unrelated EnhancedStorage feature.
const fn key(pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
        pid,
    }
}
const COMMAND: PROPERTYKEY = key(2);
const ICON: PROPERTYKEY = key(3);
const NAME: PROPERTYKEY = key(4);
const ID: PROPERTYKEY = key(5);

struct Apartment(bool);
impl Apartment {
    fn enter() -> io::Result<Self> {
        let status = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        // The host may own an existing MTA. Never uninitialize that apartment.
        if status == RPC_E_CHANGED_MODE {
            return Ok(Self(false));
        }
        status.ok()?;
        Ok(Self(true))
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

fn set_text(store: &IPropertyStore, key: PROPERTYKEY, text: &str) -> io::Result<()> {
    let mut value = PROPVARIANT::default();
    unsafe {
        PropVariantChangeType(
            &mut value,
            &PROPVARIANT::from(text),
            PVCHF_DEFAULT,
            VT_LPWSTR,
        )?;
        store.SetValue(&key, &value)?;
    }
    Ok(())
}

pub(crate) fn set_process_id() -> io::Result<()> {
    Ok(unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(APP_ID)) }?)
}

fn reset(store: &IPropertyStore) {
    for prop in [ID, COMMAND, NAME, ICON] {
        unsafe {
            let _ = store.SetValue(&prop, &PROPVARIANT::default());
        }
    }
}

fn window_store(hwnd: isize) -> io::Result<IPropertyStore> {
    if hwnd == 0 {
        return Err(invalid());
    }
    Ok(unsafe { SHGetPropertyStoreForWindow(HWND(hwnd as _)) }?)
}

pub(crate) fn configure_window(hwnd: isize, launcher: &Path) -> io::Result<()> {
    let path = launcher
        .to_str()
        .filter(|s| launcher.is_absolute() && !s.contains(['"', '\0']))
        .ok_or_else(invalid)?;
    let _apt = Apartment::enter()?;
    let store = window_store(hwnd)?;
    // The shell reads the complete relaunch set when the window's ID changes.
    let result = (|| {
        set_text(&store, COMMAND, &format!("\"{path}\""))?;
        set_text(&store, NAME, &format!("@{path},-101"))?;
        set_text(&store, ICON, &format!("{path},0"))?;
        set_text(&store, ID, APP_ID)
    })();
    if result.is_err() {
        reset(&store);
    }
    result
}

pub(crate) fn clear_window(hwnd: isize) {
    if let Ok(_apt) = Apartment::enter()
        && let Ok(store) = window_store(hwnd)
    {
        reset(&store);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Link {
    pub(crate) target: PathBuf,
    pub(crate) app_id: String,
    pub(crate) arguments: String,
    pub(crate) icon: PathBuf,
    pub(crate) icon_index: i32,
    pub(crate) working_dir: PathBuf,
    description: String,
    hotkey: u16,
    show: i32,
    stamp: [u8; 32],
}

fn string_field(get: impl FnOnce(&mut [u16]) -> windows::core::Result<()>) -> io::Result<String> {
    let mut buf = vec![0u16; 32768];
    get(&mut buf)?;
    let n = buf.iter().position(|&c| c == 0).ok_or_else(invalid)?;
    if n == buf.len() - 1 {
        return Err(invalid());
    }
    String::from_utf16(&buf[..n]).map_err(|_| invalid())
}

// Keep the original open without write sharing. Read the shell link from
// memory so that COM cannot save to the original or resolve a missing target.
fn load(path: &Path) -> io::Result<(File, IShellLinkW, Link)> {
    let meta = symlink_metadata(path)?;
    if !path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("lnk"))
        || !meta.is_file()
        || meta.file_attributes()
            & (FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_READONLY)
            != 0
        || identity::canonical(path).is_none()
    {
        return Err(invalid());
    }
    let mut file = identity::open(path, FILE_READ_DATA, FILE_SHARE_READ | FILE_SHARE_DELETE)?;
    let identity = identity::stable(&file).ok_or_else(invalid)?;
    if file.metadata()?.len() > 4 * 1024 * 1024 || !plain_stream(&file, false) {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let stamp = Sha256::new()
        .chain_update(identity.fingerprint())
        .chain_update(&bytes)
        .finalize()
        .into();
    unsafe {
        let shell: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let stream = SHCreateMemStream(Some(&bytes)).ok_or_else(invalid)?;
        shell.cast::<IPersistStream>()?.Load(&stream)?;
        let props: IPropertyStore = shell.cast()?;
        let id = props.GetValue(&ID)?;
        let mut index = 0;
        let result = Link {
            target: string_field(|buf| shell.GetPath(buf, null_mut(), SLGP_RAWPATH.0 as u32))?
                .into(),
            app_id: if id.is_empty() {
                String::new()
            } else {
                string_field(|buf| PropVariantToString(&id, buf))?
            },
            arguments: string_field(|buf| shell.GetArguments(buf))?,
            icon: string_field(|buf| shell.GetIconLocation(buf, &mut index))?.into(),
            icon_index: index,
            working_dir: string_field(|buf| shell.GetWorkingDirectory(buf))?.into(),
            description: string_field(|buf| shell.GetDescription(buf))?,
            hotkey: shell.GetHotkey()?,
            show: shell.GetShowCmd()?.0,
            stamp,
        };
        Ok((file, shell, result))
    }
}

pub(crate) fn read_link(link: &Path) -> io::Result<Link> {
    let _apt = Apartment::enter()?;
    Ok(load(link)?.2)
}

pub(crate) fn retarget_link(link: &Path, previous: &Link, launcher: &Path) -> io::Result<()> {
    if !launcher.is_file()
        || identity::canonical(launcher).is_none()
        || !launcher
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || (!previous.app_id.is_empty() && previous.app_id != APP_ID)
    {
        return Err(invalid());
    }
    let _apt = Apartment::enter()?;
    let (guard, shell, mut expected) = load(link)?;
    if expected != *previous {
        return Err(invalid());
    }
    let parent = link.parent().ok_or_else(invalid)?;
    let temp = tempfile::Builder::new()
        .suffix(".lnk")
        .tempfile_in(parent)?
        .into_temp_path();
    let new_path = HSTRING::from(launcher.as_os_str());
    let props: IPropertyStore = shell.cast()?;
    unsafe {
        shell.SetPath(&new_path)?;
        // SetPath may update Start in when it matched the previous target's folder.
        shell.SetWorkingDirectory(&HSTRING::from(previous.working_dir.as_os_str()))?;
        if !expected.icon.as_os_str().is_empty()
            && path_key(&expected.icon) == path_key(&previous.target)
        {
            shell.SetIconLocation(&new_path, expected.icon_index)?;
            expected.icon = launcher.to_owned();
        }
        set_text(&props, ID, APP_ID)?;
        props.Commit()?;
        shell
            .cast::<IPersistFile>()?
            .Save(&HSTRING::from(temp.as_os_str()), true)?;
    }
    let (staged, _, actual) = load(&temp)?;
    expected.stamp = actual.stamp;
    expected.app_id = APP_ID.into();
    expected.target = launcher.to_owned();
    if actual != expected
        || identity::inspect(link) != Some(identity::identify(&guard).ok_or_else(invalid)?)
        || identity::inspect(&temp) != Some(identity::identify(&staged).ok_or_else(invalid)?)
    {
        return Err(invalid());
    }
    // Same-directory rename. If Explorer has locked the destination, leave
    // the original intact and remove only our uncommitted temporary file.
    drop(staged);
    drop(guard);
    temp.persist(link).map_err(|err| err.error)?;
    let filename = HSTRING::from(link.as_os_str());
    unsafe {
        SHChangeNotify(
            SHCNE_UPDATEITEM,
            SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
            Some(filename.as_ptr().cast()),
            None,
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::windows::fs::OpenOptionsExt};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWMAXIMIZED;
    fn fixture(folder: &Path, custom: bool) -> (PathBuf, PathBuf) {
        let _apt = Apartment::enter().unwrap();
        let old = folder.join("青屿 previous.exe");
        let sub = folder.join("FileSkiff 目录");
        fs::create_dir(&sub).unwrap();
        let new = sub.join("FileSkiff.exe");
        let path = folder.join("FileSkiff.lnk");
        fs::write(&old, b"old").unwrap();
        fs::write(&new, b"new").unwrap();
        unsafe {
            let shell: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            shell.SetPath(&HSTRING::from(old.as_os_str())).unwrap();
            shell
                .SetWorkingDirectory(&HSTRING::from(folder.as_os_str()))
                .unwrap();
            if custom {
                shell
                    .SetDescription(&HSTRING::from("保持自定义字段"))
                    .unwrap();
                shell
                    .SetArguments(&HSTRING::from("--open \"D:\\文档 文件夹\""))
                    .unwrap();
                shell.SetHotkey(0x0241).unwrap();
                shell.SetShowCmd(SW_SHOWMAXIMIZED).unwrap();
                shell
                    .SetIconLocation(&HSTRING::from(folder.join("my icon.ico").as_os_str()), 1)
                    .unwrap();
            }
            shell
                .cast::<IPersistFile>()
                .unwrap()
                .Save(&HSTRING::from(path.as_os_str()), true)
                .unwrap();
        }
        (path, new)
    }

    #[test]
    fn updates_default_and_custom_links_without_losing_metadata() {
        for custom in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let (path, exe) = fixture(temp.path(), custom);
            let before = read_link(&path).unwrap();
            assert!(before.app_id.is_empty());
            retarget_link(&path, &before, &exe).unwrap();
            let after = read_link(&path).unwrap();
            assert_eq!(after.target, exe);
            assert_eq!(after.app_id, APP_ID);
            assert_eq!(before.arguments, after.arguments);
            assert_eq!(before.working_dir, after.working_dir);
            assert_eq!(before.description, after.description);
            assert_eq!(before.icon, after.icon);
            assert_eq!(before.show, after.show);
            assert_eq!(before.hotkey, after.hotkey);
            assert!(retarget_link(&path, &before, &exe).is_err());
        }
    }

    #[test]
    fn locked_or_swapped_shortcut_is_not_replaced() {
        let temp = tempfile::tempdir().unwrap();
        let (path, exe) = fixture(temp.path(), false);
        let before = read_link(&path).unwrap();
        let bytes = fs::read(&path).unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&path)
            .unwrap();
        assert!(retarget_link(&path, &before, &exe).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        drop(lock);
        fs::rename(&path, temp.path().join("old.lnk")).unwrap();
        fs::write(&path, &bytes).unwrap();
        assert!(retarget_link(&path, &before, &exe).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 4);
    }

    #[test]
    fn hidden_window_reports_the_stable_launch_command_and_clears_all_values() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPED,
        };
        use windows::core::w;
        let _apt = Apartment::enter().unwrap();
        let launcher = std::env::temp_dir().join("青屿 FileSkiff.exe");
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_OVERLAPPED,
                0,
                0,
                10,
                10,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let handle = hwnd.0 as isize;
        configure_window(handle, &launcher).unwrap();
        let store = window_store(handle).unwrap();
        for (prop, expected) in [
            (COMMAND, format!("\"{}\"", launcher.display())),
            (ICON, format!("{},0", launcher.display())),
            (NAME, format!("@{},-101", launcher.display())),
            (ID, APP_ID.to_string()),
        ] {
            let value = unsafe { store.GetValue(&prop) }.unwrap();
            assert_eq!(value.vt(), VT_LPWSTR);
            let text = string_field(|b| unsafe { PropVariantToString(&value, b) }).unwrap();
            assert_eq!(text, expected);
        }
        clear_window(handle);
        for prop in [ID, NAME, COMMAND, ICON] {
            assert!(unsafe { store.GetValue(&prop) }.unwrap().is_empty());
        }
        drop(store);
        unsafe { DestroyWindow(hwnd) }.unwrap();
    }
}
