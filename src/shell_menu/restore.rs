//! A per-user desktop-background verb, independent of "Open in FileSkiff".
//! Never change the default verb or execute a path supplied by the shell.
use super::{CLASSES, Entry, Key, Result, Transaction, conflict, notify, t};
use std::path::Path;

const SUFFIX: &str = r"DesktopBackground\shell\FileSkiff.RestoreDesktop";
const LABELS: [&str; 5] = [
    "恢复青屿桌面",
    "Restore FileSkiff desktop",
    "恢復青嶼桌面",
    "FileSkiff デスクトップを復元",
    "FileSkiff 바탕 화면 복원",
];

pub(crate) fn label() -> &'static str {
    t("恢复青屿桌面", "Restore FileSkiff desktop")
}

fn command(exe: &str) -> String {
    format!(r#""{exe}" --restore-desktop"#)
}

fn inspect(root: &str, exe: &str, tx: Option<&Transaction>) -> Result<Entry> {
    let path = format!(r"{root}\{SUFFIX}");
    let Some(key) = Key::open(&path, tx)? else {
        return Ok(Entry::Missing);
    };
    let Some(child) = Key::open(&format!(r"{path}\command"), tx)? else {
        return Ok(Entry::Conflict);
    };
    // The installation may have switched languages since leaving the desktop.
    for name in LABELS {
        if key.matches("MUIVerb", name)? != Some(true) {
            continue;
        }
        let icon = format!(r#""{exe}",0"#);
        let fields = [
            ("MUIVerb", name),
            ("Icon", icon.as_str()),
            ("NeverDefault", ""),
        ];
        if key.inspect(&fields, 1)? == Entry::Current
            && child.inspect(&[("", &command(exe))], 0)? == Entry::Current
        {
            return Ok(Entry::Current);
        }
        break;
    }
    Ok(Entry::Conflict)
}

fn stage(root: &str, exe: &str, visible: bool, tx: &Transaction) -> Result<bool> {
    let path = format!(r"{root}\{SUFFIX}");
    let child = format!(r"{path}\command");
    match (inspect(root, exe, Some(tx))?, visible) {
        (Entry::Missing, false) => Ok(false),
        (Entry::Missing, true) => {
            let key = Key::create(&path, tx)?;
            key.set("MUIVerb", label())?;
            key.set("Icon", &format!(r#""{exe}",0"#))?;
            key.set("NeverDefault", "")?;
            Key::create(&child, tx)?.set("", &command(exe))?;
            Ok(true)
        }
        (Entry::Current, true) => {
            let key = Key::open(&path, Some(tx))?.ok_or_else(conflict)?;
            if key.matches("MUIVerb", label())? == Some(true) {
                return Ok(false);
            }
            key.set("MUIVerb", label())?;
            Ok(true)
        }
        (Entry::Current, false) => {
            Key::delete(&child, tx)?;
            Key::delete(&path, tx)?;
            Ok(true)
        }
        _ => Err(conflict()),
    }
}

pub(crate) fn set(exe: &Path, visible: bool) -> Result<()> {
    let exe = exe.to_str().ok_or_else(conflict)?;
    if !visible && inspect(CLASSES, exe, None)? == Entry::Missing {
        return Ok(());
    }
    let tx = Transaction::begin()?;
    if stage(CLASSES, exe, visible, &tx)? {
        tx.commit()?;
        notify();
    }
    Ok(())
}

pub(super) fn cleanup_target(exe: &Path) -> Result<Option<String>> {
    let path = exe.to_str().ok_or_else(conflict)?;
    match inspect(CLASSES, path, None)? {
        Entry::Missing => Ok(None),
        Entry::Current => Ok(Some(path.into())),
        _ => {
            let helper = crate::packages::desktop::owned_launcher(exe).ok_or_else(conflict)?;
            let helper = helper.to_str().ok_or_else(conflict)?;
            if inspect(CLASSES, helper, None)? != Entry::Current {
                return Err(conflict());
            }
            Ok(Some(helper.into()))
        }
    }
}

pub(super) fn remove_checked(exe: &str, tx: &Transaction) -> Result<()> {
    if !stage(CLASSES, exe, false, tx)? {
        return Err(crate::integration_cleanup::changed());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const EXE: &str = r"C:\程序 Files\FileSkiff.exe";
    #[test]
    fn exact_path_and_no_external_argument() {
        assert_eq!(
            command(EXE),
            r#""C:\程序 Files\FileSkiff.exe" --restore-desktop"#
        );
    }
    #[test]
    fn desktop_verb_is_reversible_and_respects_foreign_entries() {
        // Roll the complete transaction back under a disposable non-shell key.
        let root = format!(
            r"Software\FileSkiff.Restore.Test.{:016x}",
            getrandom::u64().unwrap()
        );
        let tx = Transaction::begin().unwrap();
        assert!(stage(&root, EXE, true, &tx).unwrap());
        assert!(!stage(&root, EXE, true, &tx).unwrap());
        assert!(stage(&root, r"C:\Other\FileSkiff.exe", false, &tx).is_err());
        let path = format!(r"{root}\{SUFFIX}");
        let key = Key::open(&path, Some(&tx)).unwrap().unwrap();
        key.set("MUIVerb", LABELS[2]).unwrap();
        assert!(inspect(&root, EXE, Some(&tx)).unwrap() == Entry::Current);
        drop(key);
        assert!(stage(&root, EXE, false, &tx).unwrap());
        assert!(inspect(&root, EXE, Some(&tx)).unwrap() == Entry::Missing);
        drop(tx);
        assert!(Key::open(&root, None).unwrap().is_none());
    }
    #[test]
    fn customized_command_is_neither_replaced_nor_deleted() {
        let root = format!(
            r"Software\FileSkiff.Restore.Test.{:016x}",
            getrandom::u64().unwrap()
        );
        let tx = Transaction::begin().unwrap();
        stage(&root, EXE, true, &tx).unwrap();
        let path = format!(r"{root}\{SUFFIX}\command");
        let key = Key::open(&path, Some(&tx)).unwrap().unwrap();
        key.set("", "custom").unwrap();
        assert!(stage(&root, EXE, false, &tx).is_err());
        assert!(stage(&root, EXE, true, &tx).is_err());
        assert_eq!(key.matches("", "custom").unwrap(), Some(true));
    }
}
