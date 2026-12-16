//! Opt-in Windows sign-in for this user. The caller supplies the verified
//! desktop launcher for managed builds or the portable executable itself.
use crate::{
    i18n::t,
    integration_cleanup::changed,
    packages::desktop::owned_launcher,
    user_registry::{Key, Transaction, check, wide},
};
use std::path::{Path, PathBuf};
use windows_sys::Win32::System::Registry::RegDeleteValueW;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "FileSkiff";

fn conflict() -> String {
    t(
        "登录启动项属于其他安装或无法验证，将予以保留。",
        "The sign-in entry belongs to another installation or cannot be verified. It will be kept.",
    )
    .into()
}

fn command(target: &Path) -> Result<String, String> {
    let path = target.to_str().ok_or_else(changed)?;
    if !target.is_absolute()
        || !target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        || path.contains(['\0', '\r', '\n', '"'])
    {
        return Err(changed());
    }
    Ok(format!(r#""{path}" --standby"#))
}

pub(super) fn status(target: &Path) -> Result<bool, String> {
    let Some(key) = Key::open(RUN, None)? else {
        return Ok(false);
    };
    match key.matches(NAME, &command(target)?)? {
        Some(true) => Ok(true),
        Some(false) => Err(conflict()),
        None => Ok(false),
    }
}

fn stage(root: &str, target: &Path, enabled: bool, tx: &Transaction) -> Result<(), String> {
    let value = command(target)?;
    // Windows limits a Run command line to 260 characters, including the
    // quoting and arguments. Do not register an unusable or truncated path.
    if enabled && value.encode_utf16().count() > 260 {
        return Err(t(
            "登录启动命令过长，请将青屿移到较短的路径。",
            "The sign-in command is too long. Move FileSkiff to a shorter path.",
        )
        .into());
    }
    let key = match Key::open(root, Some(tx))? {
        Some(key) => key,
        None if !enabled => return Ok(()),
        None => Key::create_new(root, tx)?.ok_or_else(conflict)?,
    };
    match key.matches(NAME, &value)? {
        Some(false) => Err(conflict()),
        None if enabled => key.set(NAME, &value),
        Some(true) if !enabled => check(unsafe { RegDeleteValueW(key.0, wide(NAME).as_ptr()) }),
        _ => Ok(()),
    }
}

pub(super) fn set(target: &Path, enabled: bool) -> Result<(), String> {
    let tx = Transaction::begin()?;
    stage(RUN, target, enabled, &tx)?;
    tx.commit()
}

// Only commands owned at preview time are candidates for uninstall. Recheck
// both the managed target and the exact value inside the final transaction.
#[derive(Clone)]
pub(crate) struct Cleanup {
    exe: PathBuf,
    target: PathBuf,
}

impl Cleanup {
    pub(crate) fn inspect(exe: &Path) -> Result<Option<Self>, String> {
        let Some(key) = Key::open(RUN, None)? else {
            return Ok(None);
        };
        Self::inspect_value(&key, exe)
    }

    fn inspect_value(key: &Key, exe: &Path) -> Result<Option<Self>, String> {
        let target = match key.matches(NAME, &command(exe)?)? {
            None => return Ok(None),
            Some(true) => exe.to_owned(),
            Some(false) => {
                let helper = owned_launcher(exe).ok_or_else(conflict)?;
                if key.matches(NAME, &command(&helper)?)? != Some(true) {
                    return Err(conflict());
                }
                helper
            }
        };
        Ok(Some(Self {
            exe: exe.to_owned(),
            target,
        }))
    }

    pub(crate) fn stage(&self, tx: &Transaction) -> Result<(), String> {
        self.stage_at(RUN, tx)
    }

    fn stage_at(&self, root: &str, tx: &Transaction) -> Result<(), String> {
        if self.target != self.exe && owned_launcher(&self.exe).as_ref() != Some(&self.target) {
            return Err(changed());
        }
        stage(root, &self.target, false, tx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, RegSetValueExW};

    const EXE: &str = r"C:\应用 文件\FileSkiff.exe";
    // Deliberately outside the Run key. The transaction is never committed.
    fn scratch() -> String {
        format!(
            r"Software\FileSkiff.Login.Test.{:016x}",
            getrandom::u64().unwrap()
        )
    }

    #[test]
    fn sign_in_is_opt_in_exactly_quoted_and_removes_only_our_value() {
        let root = scratch();
        let target = Path::new(EXE);
        let tx = Transaction::begin().unwrap();
        stage(&root, target, false, &tx).unwrap();
        assert!(Key::open(&root, Some(&tx)).unwrap().is_none());
        stage(&root, target, true, &tx).unwrap();
        let key = Key::open(&root, Some(&tx)).unwrap().unwrap();
        let expected = r#""C:\应用 文件\FileSkiff.exe" --standby"#;
        assert_eq!(key.matches(NAME, expected).unwrap(), Some(true));
        key.set("Other", "unrelated").unwrap();
        stage(&root, target, true, &tx).unwrap();
        let plan = Cleanup::inspect_value(&key, target).unwrap().unwrap();
        plan.stage_at(&root, &tx).unwrap();
        assert_eq!(key.matches(NAME, expected).unwrap(), None);
        assert_eq!(key.matches("Other", "unrelated").unwrap(), Some(true));
        stage(&root, target, false, &tx).unwrap();
        drop(key);
        drop(tx);
        assert!(Key::open(&root, None).unwrap().is_none());
    }

    #[test]
    fn conflicts_and_retargeted_entries_are_never_overwritten_or_removed() {
        let root = scratch();
        let target = Path::new(EXE);
        let tx = Transaction::begin().unwrap();
        stage(&root, target, true, &tx).unwrap();
        let key = Key::open(&root, Some(&tx)).unwrap().unwrap();
        let plan = Cleanup::inspect_value(&key, target).unwrap().unwrap();
        for other in [
            r#""C:\Elsewhere\FileSkiff.exe" --standby"#,
            r#""C:\应用 文件\FileSkiff.exe" --standby --other"#,
            r#""C:\应用 文件\FileSkiff.exe""#,
            "unrelated.exe",
        ] {
            key.set(NAME, other).unwrap();
            assert!(Cleanup::inspect_value(&key, target).is_err());
            assert!(plan.stage_at(&root, &tx).is_err());
            assert!(stage(&root, target, true, &tx).is_err());
            assert!(stage(&root, target, false, &tx).is_err());
            assert_eq!(key.matches(NAME, other).unwrap(), Some(true));
        }
        let data = wide(&command(target).unwrap());
        check(unsafe {
            RegSetValueExW(
                key.0,
                wide(NAME).as_ptr(),
                0,
                REG_EXPAND_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        })
        .unwrap();
        assert!(plan.stage_at(&root, &tx).is_err());
        assert!(stage(&root, target, true, &tx).is_err());
    }

    #[test]
    fn invalid_sign_in_paths_leave_no_keys() {
        let root = scratch();
        let tx = Transaction::begin().unwrap();
        let long = format!(r"C:\{}\FileSkiff.exe", "长".repeat(260));
        for input in ["FileSkiff.exe", r#"C:\a"b.exe"#, r"C:\foo.cmd", &long] {
            assert!(stage(&root, Path::new(input), true, &tx).is_err());
        }
        assert!(Key::open(&root, Some(&tx)).unwrap().is_none());
    }
}
