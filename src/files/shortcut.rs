//! Only explicit shell opens may offer to recycle a broken shortcut.
//! A preview, failed shell association or missing working directory is not evidence.
use super::{Apartment, identity, recycling, wide};
use crate::i18n::t;
use std::{
    collections::HashSet,
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    ptr,
    sync::{LazyLock, Mutex},
};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
        UI::Shell::{
            IShellLinkDataList, IShellLinkW, SLDF_FORCE_UNCNAME, SLDF_HAS_DARWINID,
            SLDF_HAS_EXP_SZ, SLDF_PREFER_ENVIRONMENT_PATH, SLGP_RAWPATH, SLR_NO_UI, SLR_NOSEARCH,
            SLR_NOUPDATE, ShellLink,
        },
    },
    core::{Interface, PCWSTR},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    },
    UI::{Controls::*, WindowsAndMessaging::GetWindowThreadProcessId},
};

pub(crate) fn is_link(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

#[derive(PartialEq, Eq, Debug)]
struct Missing {
    target: PathBuf,
    stamp: String,
    change: i64,
}

fn fixed(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, 58, 92, 0];
    path.is_absolute() && unsafe { super::GetDriveTypeW(root.as_ptr()) } == 3
}

// Never infer "missing" from an unavailable drive, an access error, a
// disconnected mount or a broken reparse point along the way.
fn missing_local(target: &Path) -> bool {
    if !fixed(target)
        || target.parent().is_none()
        || target
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }
    let not_found = |err: &std::io::Error| matches!(err.raw_os_error(), Some(2 | 3));
    if !fs::symlink_metadata(target).is_err_and(|e| not_found(&e)) {
        return false;
    }
    for parent in target.ancestors().skip(1) {
        match fs::symlink_metadata(parent) {
            Ok(m)
                if m.is_dir()
                    && m.file_attributes()
                        & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE)
                        == 0 => {}
            Err(e) if parent.parent().is_some() && not_found(&e) => {}
            _ => return false,
        }
    }
    true
}

fn missing_link(path: &Path) -> Option<Missing> {
    if !is_link(path) || !fixed(path) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file()
        || meta.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE) != 0
    {
        return None;
    }
    let file = identity::open(path, 0, FILE_SHARE_READ | FILE_SHARE_DELETE).ok()?;
    identity::stable(&file)?;
    let stamp = recycling::stamp(path)?;
    let change = identity::change_time(&file)?;
    let _apt = Apartment::enter().ok()?;
    let target = unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let name = wide(path);
        persist.Load(PCWSTR(name.as_ptr()), STGM_READ).ok()?;
        let flags = link.cast::<IShellLinkDataList>().ok()?.GetFlags().ok()?;
        if flags
            & (SLDF_HAS_DARWINID.0
                | SLDF_HAS_EXP_SZ.0
                | SLDF_PREFER_ENVIRONMENT_PATH.0
                | SLDF_FORCE_UNCNAME.0) as u32
            != 0
        {
            return None;
        }
        let mut raw = vec![0u16; 32768];
        link.GetPath(&mut raw, ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .ok()?;
        let value = String::from_utf16(&raw[..raw.iter().position(|v| *v == 0)?]).ok()?;
        if value.contains(['%', '"', '\r', '\n']) {
            return None;
        }
        let target = PathBuf::from(value);
        if !missing_local(&target) {
            return None;
        }
        // Give Shell link tracking a bounded opportunity to locate a moved
        // item. Don't search for a similarly named file or save any changes.
        let resolve = (SLR_NO_UI.0 | SLR_NOSEARCH.0 | SLR_NOUPDATE.0) as u32 | (800u32 << 16);
        // Resolve can return S_FALSE for a missing path. The projected
        // Result<()> maps both S_FALSE and S_OK to Ok(()), so keep the HRESULT.
        let status = (Interface::vtable(&link).Resolve)(link.as_raw(), HWND::default(), resolve);
        if status == windows::Win32::Foundation::S_OK {
            return None;
        }
        target
    };
    if identity::change_time(&file) != Some(change)
        || recycling::stamp(path).as_ref() != Some(&stamp)
    {
        return None;
    }
    Some(Missing {
        target,
        stamp,
        change,
    })
}

const KEEP: i32 = 100;
const RECYCLE: i32 = 101;
const PROPERTIES: i32 = 102;
fn ask(owner: isize, path: &Path, missing: &Missing) -> i32 {
    let title = wide("FileSkiff");
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let heading = wide(
        crate::i18n::fmt!("找不到“{name}”的目标","The target of “{name}” was not found"; name),
    );
    let target = missing.target.display();
    let body = wide(crate::i18n::fmt!(
        "原目标路径不存在：\n{target}\n\n要将这个快捷方式移入回收站吗？只会移除快捷方式，不会删除目标文件或文件夹。",
        "The original target path is missing:\n{target}\n\nMove this shortcut to the Recycle Bin? Only the shortcut will be removed. The target file or folder will be left alone.";target
    ));
    let details = wide(path);
    let labels = [
        (KEEP, wide(t("保留", "Keep"))),
        (PROPERTIES, wide(t("属性", "Properties"))),
        (RECYCLE, wide(t("移入回收站", "Move to Recycle Bin"))),
    ];
    let buttons = labels.each_ref().map(|(id, s)| TASKDIALOG_BUTTON {
        nButtonID: *id,
        pszButtonText: s.as_ptr(),
    });
    let mut pid = 0;
    if owner != 0 {
        unsafe { GetWindowThreadProcessId(owner as _, &mut pid) };
        if pid != std::process::id() {
            return KEEP;
        }
    }
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner as _,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION
            | if owner != 0 {
                TDF_POSITION_RELATIVE_TO_WINDOW
            } else {
                0
            },
        pszWindowTitle: title.as_ptr(),
        pszMainInstruction: heading.as_ptr(),
        pszContent: body.as_ptr(),
        pszExpandedInformation: details.as_ptr(),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: KEEP,
        cxWidth: 320,
        ..Default::default()
    };
    let mut selected = KEEP;
    if unsafe { TaskDialogIndirect(&config, &mut selected, ptr::null_mut(), ptr::null_mut()) } < 0 {
        KEEP
    } else {
        selected
    }
}

fn recycle_confirmed(path: &Path, missing: &Missing) -> Result<bool, String> {
    let changed = || {
        t(
            "快捷方式或目标已变化，已保留快捷方式。",
            "The shortcut or its target changed. The shortcut was kept.",
        )
        .to_owned()
    };
    if !unchanged(path, missing) {
        return Err(changed());
    }
    // The deletion API receives exactly one path, the .lnk itself, plus
    // the original identity for its final preflight. Never delete directly.
    let name = path.to_str().ok_or_else(changed)?.to_owned();
    let result = super::recycle(&[name], Some(std::slice::from_ref(&missing.stamp)))?;
    if result["completed"] == 1 && result["failures"].as_array().is_some_and(Vec::is_empty) {
        Ok(true)
    } else {
        Err(result["failures"][0]["reason"]
            .as_str()
            .unwrap_or_else(|| {
                t(
                    "未确认移入回收站，请检查原位置。",
                    "Recycling was not confirmed. Check the original location.",
                )
            })
            .to_owned())
    }
}

fn unchanged(path: &Path, missing: &Missing) -> bool {
    missing_link(path).as_ref() == Some(missing) && missing_local(&missing.target)
}

static PROMPTS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
struct Prompt(String);
impl Drop for Prompt {
    fn drop(&mut self) {
        if let Ok(mut prompts) = PROMPTS.lock() {
            prompts.remove(&self.0);
        }
    }
}

// Run on a worker. True means the shortcut was actually recycled.
pub(crate) fn open(name: &str, owner: isize) -> Result<bool, String> {
    let path = super::absolute(name)?;
    let Some(broken) = missing_link(path) else {
        return super::open(name).map(|_| false);
    };
    let key = super::path_key(path);
    if !PROMPTS.lock().is_ok_and(|mut set| set.insert(key.clone())) {
        return Ok(false);
    }
    let _showing = Prompt(key);
    match ask(owner, path, &broken) {
        RECYCLE => recycle_confirmed(path, &broken),
        PROPERTIES if recycling::stamp(path).as_ref() == Some(&broken.stamp) => {
            super::show_properties(name).map(|_| false)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(file: &Path, target: &Path) {
        let _apt = Apartment::enter().unwrap();
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(wide(target).as_ptr())).unwrap();
            let persist: IPersistFile = link.cast().unwrap();
            persist.Save(PCWSTR(wide(file).as_ptr()), true).unwrap();
        }
    }

    #[test]
    fn only_local_missing_paths_are_candidates() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("示例.LNK");
        let file = temp.path().join("中文 程序.exe");
        let folder = temp.path().join("folder");
        fs::write(&file, b"not a real application").unwrap();
        fs::create_dir(&folder).unwrap();
        assert!(is_link(&link));
        assert!(!is_link(Path::new("shortcut.url")));
        assert!(!is_link(Path::new("test.lnk.txt")));
        assert!(!missing_local(Path::new(r"\\server\offline\share.exe")));
        assert!(!missing_local(Path::new("relative.exe")));
        assert!(!missing_local(&folder));
        assert!(!missing_local(&file));
        create(&link, &file);
        assert!(missing_link(&link).is_none());
        let folder_link = temp.path().join("folder.lnk");
        create(&folder_link, &folder);
        assert!(missing_link(&folder_link).is_none());
        let invalid = temp.path().join("invalid.lnk");
        fs::write(&invalid, b"invalid").unwrap();
        assert!(missing_link(&invalid).is_none());
    }

    #[test]
    fn a_restored_target_or_replaced_link_invalidates_consent() {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("missing.lnk");
        let target = temp.path().join("not present.exe");
        create(&link, &target);
        let old = missing_link(&link).expect("a missing local target");
        assert_eq!(old.target, target);
        assert!(unchanged(&link, &old));
        fs::write(&target, b"restored").unwrap();
        assert!(!unchanged(&link, &old));
        assert!(link.is_file());
        fs::remove_file(&target).unwrap();
        fs::rename(&link, temp.path().join("old.lnk")).unwrap();
        create(&link, &target);
        assert!(!unchanged(&link, &old));
        assert!(link.is_file());
    }

    #[test]
    fn missing_directory_and_retargeted_shortcut() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("folder.lnk");
        let folder = temp.path().join("项目目录");
        fs::create_dir(&folder).unwrap();
        create(&path, &folder);
        fs::remove_dir(&folder).unwrap();
        let missing = missing_link(&path).unwrap();
        assert_eq!(missing.target, folder);
        create(&path, &temp.path().join("another missing target"));
        assert!(!unchanged(&path, &missing));
        assert!(path.is_file());
    }
}
