//! The only computer-wide registration is our own out-of-process class.
//! Per-user directory choices live separately in direct.rs. Neither the
//! elevated entry nor the registry transaction accepts any path or class ID.
use super::{CLASS, conflict, image};
use crate::user_registry::{Key, Transaction, check, wide};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*};
type Result<T> = std::result::Result<T, String>;

const APP: &str = "{DFEB2FF5-1D8A-42C5-B446-AF55759788C4}";
const LABEL: &str = "FileSkiff Folder Bridge";

struct Entry {
    path: String,
    view: u32,
    children: u32,
    values: Vec<(&'static str, String)>,
}
fn layout() -> Result<Vec<Entry>> {
    let image = image::path()?;
    let file = image.to_str().ok_or_else(conflict)?;
    if !image.is_absolute() || file.contains('"') {
        return Err(conflict());
    }
    let mut all = vec![Entry {
        path: format!(r"SOFTWARE\Classes\AppID\{APP}"),
        view: KEY_WOW64_64KEY,
        children: 0,
        values: vec![
            ("", LABEL.into()),
            ("RunAs", "Interactive User".into()),
            ("FileSkiff.Owner", image::owner()?),
        ],
    }];
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        let class = format!(r"SOFTWARE\Classes\CLSID\{CLASS}");
        all.push(Entry {
            path: class.clone(),
            view,
            children: 1,
            values: vec![("", LABEL.into()), ("AppID", APP.into())],
        });
        all.push(Entry {
            path: format!(r"{class}\LocalServer32"),
            view,
            children: 0,
            values: vec![
                ("", format!(r#""{file}" --fileskiff-folder-com"#)),
                ("ServerExecutable", file.into()),
            ],
        });
    }
    Ok(all)
}
impl Entry {
    fn exists_and_matches(&self, tx: Option<&Transaction>) -> Result<bool> {
        let name = wide(&self.path);
        let mut raw = null_mut();
        let flags = KEY_READ | self.view;
        let code = unsafe {
            match tx {
                None => RegOpenKeyExW(
                    HKEY_LOCAL_MACHINE,
                    name.as_ptr(),
                    REG_OPTION_OPEN_LINK,
                    flags,
                    &mut raw,
                ),
                Some(tx) => RegOpenKeyTransactedW(
                    HKEY_LOCAL_MACHINE,
                    name.as_ptr(),
                    REG_OPTION_OPEN_LINK,
                    flags,
                    &mut raw,
                    tx.0,
                    null(),
                ),
            }
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        check(code)?;
        let k = Key(raw);
        if k.counts()? != (self.children, self.values.len() as u32) {
            return Err(conflict());
        }
        for (key, value) in &self.values {
            if k.matches(key, value)? != Some(true) {
                return Err(conflict());
            }
        }
        Ok(true)
    }
    fn create(&self, tx: &Transaction) -> Result<()> {
        let mut raw = null_mut();
        let mut added = 0;
        check(unsafe {
            RegCreateKeyTransactedW(
                HKEY_LOCAL_MACHINE,
                wide(&self.path).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE | KEY_READ | self.view,
                null(),
                &mut raw,
                &mut added,
                tx.0,
                null(),
            )
        })?;
        let key = Key(raw);
        if added != REG_CREATED_NEW_KEY {
            return Err(conflict());
        }
        for (k, v) in &self.values {
            key.set(k, v)?;
        }
        Ok(())
    }
    fn remove(&self, tx: &Transaction) -> Result<()> {
        check(unsafe {
            RegDeleteKeyTransactedW(
                HKEY_LOCAL_MACHINE,
                wide(&self.path).as_ptr(),
                self.view,
                0,
                tx.0,
                null(),
            )
        })
    }
}
fn inspect(entries: &[Entry], tx: Option<&Transaction>) -> Result<bool> {
    let mut found = 0;
    for entry in entries {
        if entry.exists_and_matches(tx)? {
            found += 1
        }
    }
    if found == 0 || found == entries.len() {
        Ok(found != 0)
    } else {
        Err(conflict())
    }
}
pub(super) fn current() -> Result<bool> {
    inspect(&layout()?, None)
}
pub(super) fn set(enable: bool) -> Result<()> {
    let entries = layout()?;
    let tx = Transaction::begin()?;
    if inspect(&entries, Some(&tx))? == enable {
        return Ok(());
    }
    if enable {
        for entry in &entries {
            entry.create(&tx)?;
        }
    } else {
        for entry in entries.iter().rev() {
            entry.remove(&tx)?;
        }
    }
    if inspect(&entries, Some(&tx))? != enable {
        return Err(conflict());
    }
    tx.commit()
}
// Do not activate an existing per-user class in place of the protected server.
pub(super) fn shadowed() -> Result<bool> {
    for part in [format!(r"CLSID\{CLASS}"), format!(r"AppID\{APP}")] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let mut raw = null_mut();
            let path = format!(r"Software\Classes\{part}");
            let code = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    wide(&path).as_ptr(),
                    REG_OPTION_OPEN_LINK,
                    KEY_READ | view,
                    &mut raw,
                )
            };
            if code == ERROR_FILE_NOT_FOUND {
                continue;
            }
            check(code)?;
            drop(Key(raw));
            return Ok(true);
        }
    }
    Ok(false)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn own_class_only_in_both_views() {
        let keys = layout().unwrap();
        assert_eq!(keys.len(), 5);
        for key in &keys {
            assert!(
                key.path == format!(r"SOFTWARE\Classes\AppID\{APP}")
                    || key.path == format!(r"SOFTWARE\Classes\CLSID\{CLASS}")
                    || key.path == format!(r"SOFTWARE\Classes\CLSID\{CLASS}\LocalServer32")
            );
            assert!(!key.path.contains("Directory"));
            assert!(!key.path.contains("InprocServer"));
        }
        assert!(
            keys[0]
                .values
                .iter()
                .any(|v| v.0 == "RunAs" && v.1 == "Interactive User")
        );
    }
}
