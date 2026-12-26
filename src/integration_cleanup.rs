//! An uninstall plan refers to one executable. Never take a shortcut path,
//! registry key or command target from the webview.
use crate::{
    background::login, files::identity, i18n::t, path_entry, shell_menu, user_registry::Transaction,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::RPC_E_CHANGED_MODE,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_StartMenu, IShellLinkW,
            KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath, SLGP_RAWPATH, ShellLink,
        },
    },
    core::{GUID, Interface, PCWSTR},
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_INFO, FILE_READ_DATA, FILE_SHARE_READ, FileDispositionInfo,
    SetFileInformationByHandle,
};

type Result<T> = std::result::Result<T, String>;

pub(crate) fn changed() -> String {
    t(
        "系统集成已变化，请重新检查后再试。",
        "System integration changed. Review it and try again.",
    )
    .into()
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct CheckedFile {
    path: PathBuf,
    id: identity::Identity,
    change: i64,
    digest: [u8; 32],
}

impl CheckedFile {
    // Opening the reparse point itself and rejecting multi-link files prevents
    // uninstall from following links or removing an unrelated directory entry.
    pub(crate) fn inspect(path: &Path) -> Result<(Self, File)> {
        Self::read(path, 0)
    }

    fn read(path: &Path, access: u32) -> Result<(Self, File)> {
        if !identity::local(path)
            || identity::canonical(path.parent().ok_or_else(changed)?).is_none()
        {
            return Err(changed());
        }
        let mut file = identity::open(path, FILE_READ_DATA | access, FILE_SHARE_READ)
            .map_err(|_| changed())?;
        let id = identity::stable(&file).ok_or_else(changed)?;
        let meta = file.metadata().map_err(|_| changed())?;
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 || meta.permissions().readonly() {
            return Err(changed());
        }
        let change = identity::change_time(&file).ok_or_else(changed)?;
        let mut digest = Sha256::new();
        std::io::copy(&mut file, &mut digest).map_err(|_| changed())?;
        Ok((
            Self {
                path: path.to_owned(),
                id,
                change,
                digest: digest.finalize().into(),
            },
            file,
        ))
    }

    pub(crate) fn pin(&self) -> Result<File> {
        let (current, file) = Self::read(&self.path, DELETE)?;
        if current != *self {
            return Err(changed());
        }
        Ok(file)
    }
}

// Delete the exact object checked by pin(), never a fresh lookup by path.
pub(crate) fn dispose(file: File) -> Result<()> {
    let op = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const op).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(t(
            "无法移除已验证的集成文件。",
            "Could not remove a verified integration file.",
        )
        .into());
    }
    Ok(())
}

struct Apartment(bool);
impl Apartment {
    fn open() -> Result<Self> {
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status.is_ok() {
            Ok(Self(true))
        } else if status == RPC_E_CHANGED_MODE {
            Ok(Self(false))
        } else {
            Err(changed())
        }
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let raw = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY, None).ok()? };
    let folder = unsafe { PathBuf::from(OsString::from_wide(raw.as_wide())) };
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    Some(folder)
}

// Read the shortcut itself without asking the shell to resolve a moved
// target, run its command, or use its icon as evidence of ownership.
fn target(path: &Path) -> windows::core::Result<(PathBuf, OsString)> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let persist: IPersistFile = link.cast()?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        persist.Load(PCWSTR(wide.as_ptr()), STGM_READ)?;
        let mut buf = vec![0; 32768];
        link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        let program = PathBuf::from(OsString::from_wide(&buf[..end]));
        buf.fill(0);
        link.GetArguments(&mut buf)?;
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Ok((program, OsString::from_wide(&buf[..end])))
    }
}

fn collect_links(exe: &Path, roots: &[PathBuf]) -> (Vec<CheckedFile>, bool) {
    let mut links = Vec::new();
    let mut skipped = false;
    let Ok(_com) = Apartment::open() else {
        return (links, true);
    };
    let desktop = crate::packages::desktop::owned_launcher(exe);
    for root in roots {
        if !identity::local(root) || identity::canonical(root).is_none() {
            skipped = true;
            continue;
        }
        let Ok(entries) = fs::read_dir(root) else {
            skipped = true;
            continue;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                skipped = true;
                continue;
            };
            let path = entry.path();
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
            {
                continue;
            }
            let named = path.file_stem().is_some_and(|name| {
                name.eq_ignore_ascii_case("FileSkiff") || name == "青屿" || name == "青屿文件管理器"
            });
            let Ok((file, _read_lock)) = CheckedFile::inspect(&path) else {
                skipped |= named;
                continue;
            };
            let Ok((program, arguments)) = target(&path) else {
                skipped |= named;
                continue;
            };
            if program != exe && desktop.as_deref() != Some(program.as_path()) {
                skipped |= named;
                continue;
            }
            if !arguments.is_empty() && !arguments.eq_ignore_ascii_case("--maximized") {
                skipped = true;
                continue;
            }
            links.push(file);
        }
    }
    links.sort_by(|a, b| a.path.cmp(&b.path));
    links.dedup_by(|a, b| a.path == b.path);
    (links, skipped)
}

#[derive(Clone)]
pub(crate) struct Plan {
    path: Option<path_entry::Cleanup>,
    menu: Option<shell_menu::Cleanup>,
    direct: Option<shell_menu::direct::Cleanup>,
    login: Option<login::Cleanup>,
    shortcuts: Vec<CheckedFile>,
    warnings: Vec<String>,
}

pub(crate) fn inspect(exe: &Path) -> Result<Plan> {
    if !exe.is_absolute() || exe.to_str().is_none() {
        return Err(changed());
    }
    let mut warnings = Vec::new();
    let login = login::Cleanup::inspect(exe).unwrap_or_else(|reason| {
        warnings.push(reason);
        None
    });
    let path = path_entry::cleanup(exe).unwrap_or_else(|_| {
        warnings.push(t("命令注册属于其他安装或无法验证，已保留。","The command registration belongs to another installation or could not be verified. It will be kept.").into());
        None
    });
    let direct = shell_menu::direct::cleanup(exe)?;
    let (menu, other) = shell_menu::cleanup(exe).unwrap_or((None, true));
    if other {
        warnings.push(t("其他安装或无法验证的右键菜单项将保留。","Context menu entries for other installations or with unknown ownership will be kept.").into());
    }
    let roots: Vec<_> = [&FOLDERID_Desktop, &FOLDERID_StartMenu, &FOLDERID_Programs]
        .into_iter()
        .filter_map(known_folder)
        .collect();
    let (shortcuts, skipped) = collect_links(exe, &roots);
    if skipped || roots.len() != 3 {
        warnings.push(
            t(
                "自定义或无法验证的快捷方式将保留。",
                "Custom or unverified shortcuts will be kept.",
            )
            .into(),
        );
    }
    Ok(Plan {
        path,
        menu,
        direct,
        login,
        shortcuts,
        warnings,
    })
}

impl Plan {
    pub(crate) fn view(&self) -> Value {
        json!({"path":self.path.is_some(),"menu":self.menu.is_some()||self.direct.is_some(),"direct":self.direct.is_some(),"login":self.login.is_some(),
            "shortcuts":self.shortcuts.iter().map(|f|f.path.to_string_lossy()).collect::<Vec<_>>(),
            "warnings":self.warnings})
    }

    pub(crate) fn apply(&self, shortcuts: bool) -> Result<()> {
        let links = if shortcuts {
            self.shortcuts
                .iter()
                .map(CheckedFile::pin)
                .collect::<Result<Vec<_>>>()?
        } else {
            Vec::new()
        };
        if self.path.is_some()
            || self.menu.is_some()
            || self.login.is_some()
            || self.direct.is_some()
        {
            let tx = Transaction::begin()?;
            if let Some(login) = &self.login {
                login.stage(&tx)?;
            }
            let command = self.path.as_ref().map(|p| p.stage(&tx)).transpose()?;
            if let Some(menu) = &self.menu {
                menu.stage(&tx)?;
            }
            if let Some(direct) = &self.direct {
                direct.stage(&tx)?;
            }
            tx.commit()?;
            if self.menu.is_some() || self.direct.is_some() {
                shell_menu::notify();
            }
            if let Some(command) = command {
                command.finish()?;
            }
        }
        for link in links {
            dispose(link)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // All shortcuts belong to these temporary directories. No known folder
    // resolution, installed application, or user shell registration is used.
    fn link(path: &Path, exe: &Path, arguments: &str) {
        let _com = Apartment::open().unwrap();
        let wide = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<_>>();
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(wide(exe.as_os_str()).as_ptr()))
                .unwrap();
            if !arguments.is_empty() {
                link.SetArguments(PCWSTR(wide(arguments.as_ref()).as_ptr()))
                    .unwrap();
            }
            let persist: IPersistFile = link.cast().unwrap();
            persist
                .Save(PCWSTR(wide(path.as_os_str()).as_ptr()), true)
                .unwrap();
        }
    }

    fn fixture(exe: &Path, root: &Path) -> Plan {
        let (shortcuts, other) = collect_links(exe, &[root.to_owned()]);
        Plan {
            path: None,
            menu: None,
            direct: None,
            login: None,
            shortcuts,
            warnings: if other {
                vec!["unverified".into()]
            } else {
                vec![]
            },
        }
    }

    #[test]
    fn cleanup_shortcuts_is_opt_in_and_matches_only_the_exact_app() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let app = root.join("青屿 计划.exe");
        let other = root.join("other.exe");
        fs::write(&app, b"test").unwrap();
        fs::write(&other, b"other").unwrap();
        let direct = root.join("青屿.lnk");
        let maximized = root.join("FileSkiff desktop.LNK");
        let different = root.join("FileSkiff.lnk");
        let custom = root.join("Work.lnk");
        let nested = root.join("nested").join("App.lnk");
        fs::create_dir(root.join("nested")).unwrap();
        link(&direct, &app, "");
        link(&maximized, &app, "--maximized");
        link(&different, &other, "");
        link(&custom, &app, "--open work");
        link(&nested, &app, "");
        let plan = fixture(&app, root);
        let view = plan.view();
        let entries = view["shortcuts"].as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.contains(&json!(direct)) && entries.contains(&json!(maximized)));
        assert_eq!(view["warnings"].as_array().unwrap().len(), 1);
        plan.apply(false).unwrap();
        assert!(direct.exists() && maximized.exists());
        plan.apply(true).unwrap();
        assert!(!direct.exists() && !maximized.exists());
        for file in [&different, &custom, &nested, &app, &other] {
            assert!(file.exists())
        }
    }

    #[test]
    fn cleanup_shortcuts_recheck_every_identity_before_removing_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let app = root.join("App.exe");
        fs::write(&app, b"test").unwrap();
        let a = root.join("a.lnk");
        let b = root.join("b.lnk");
        link(&a, &app, "");
        link(&b, &app, "");
        let plan = fixture(&app, root);
        assert_eq!(plan.shortcuts.len(), 2);
        let old = root.join("original");
        fs::rename(&b, &old).unwrap();
        fs::copy(&old, &b).unwrap();
        assert!(plan.apply(true).is_err());
        assert!(a.exists() && b.exists());
        let plan = fixture(&app, root);
        fs::hard_link(&b, root.join("shared.lnk")).unwrap();
        assert!(plan.apply(true).is_err());
        assert!(a.exists() && b.exists());
        assert_eq!(fixture(&app, root).shortcuts.len(), 1);
    }
}
