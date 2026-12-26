//! Offer a per-user archive browser through Open with and Default Apps.
//! Do not even create extension keys. On systems with stale associations a
//! per-user OpenWithProgids subkey can hide the built-in Explorer handler.
use super::{ID, OWNER, application, notify};
use crate::{
    i18n::t,
    user_registry::{Key, Transaction, check, wide},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, ffi::OsStr, path::Path, ptr::null};
use windows_sys::Win32::{
    System::Registry::RegDeleteValueW,
    UI::Shell::{ASSOCF_INIT_IGNOREUNKNOWN, ASSOCSTR_PROGID, AssocQueryStringW},
};

type Result<T> = std::result::Result<T, String>;

pub(crate) const FORMATS: &[&str] = &[
    "zip", "7z", "rar", "tar", "tgz", "gz", "bz2", "xz", "zst", "txz", "tbz", "tbz2", "tzst",
];

const APP: &str = "FileSkiff";
const PROG_ID: &str = "FileSkiff.Archive";
const APPS: &str = r"Classes\Applications";
const APP_CLASS: &str = r"Applications\FileSkiff.exe";
const SUPPORTED: &str = r"Applications\FileSkiff.exe\SupportedTypes";
const OPEN: &str = r"Applications\FileSkiff.exe\shell\open\command";
const REGISTERED: &str = "RegisteredApplications";
const CAPABILITIES: &str = "Capabilities";
const TYPES: &str = r"Capabilities\FileAssociations";
const CONTAINERS: &str = "FileSkiff.Created";
const EXECUTABLE: &str = "FileSkiff.Executable";

fn conflict() -> String {
    t(
        "压缩包关联属于其他安装或已被修改，未作更改。",
        "The archive registration belongs to another installation or has been modified. No changes made.",
    )
    .into()
}

fn normalize(values: &[String]) -> Result<Vec<&'static str>> {
    if values
        .iter()
        .any(|value| !FORMATS.contains(&value.as_str()))
    {
        return Err(conflict());
    }
    Ok(FORMATS
        .iter()
        .copied()
        .filter(|ext| values.iter().any(|s| s.as_str() == *ext))
        .collect())
}

fn default_handler(ext: &str, include_manual: bool) -> bool {
    let mut value = [0u16; 512];
    let mut count = value.len() as u32;
    let hr = unsafe {
        AssocQueryStringW(
            ASSOCF_INIT_IGNOREUNKNOWN,
            ASSOCSTR_PROGID,
            wide(&format!(".{ext}")).as_ptr(),
            null(),
            value.as_mut_ptr(),
            &mut count,
        )
    };
    let Some(n) = value.iter().position(|&c| c == 0).filter(|_| hr == 0) else {
        return false;
    };
    let id = String::from_utf16_lossy(&value[..n]);
    id.eq_ignore_ascii_case(PROG_ID)
        || (include_manual
            && (id.eq_ignore_ascii_case(r"Applications\FileSkiff.exe")
                || std::env::current_exe().ok().is_some_and(|exe| {
                    exe.file_name().is_some_and(|name| {
                        id.eq_ignore_ascii_case(&format!(
                            r"Applications\{}",
                            name.to_string_lossy()
                        ))
                    })
                })))
}

pub(crate) fn is_default(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .and_then(|ext| FORMATS.iter().find(|e| e.eq_ignore_ascii_case(ext)))
        .is_some_and(|ext| default_handler(ext, true))
}

// Remember which shared parents were absent and whether the private
// Applications key was created here. Never adopt manual "Open with" entries.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Registration {
    exe: String,
    formats: Vec<&'static str>,
    created: BTreeSet<String>,
}

struct Node {
    suffix: &'static str,
    children: u32,
    values: Vec<(String, String)>,
}

impl Registration {
    fn nodes(&self) -> Vec<Node> {
        let icon = format!(r#""{}",0"#, self.exe);
        let description = format!("FileSkiff · {}", self.formats.join(", ").to_uppercase());
        let mut nodes = vec![
            Node {
                suffix: "",
                children: 3,
                values: vec![
                    ("".into(), "FileSkiff Archive".into()),
                    (OWNER.into(), ID.into()),
                    (EXECUTABLE.into(), self.exe.clone()),
                    (
                        CONTAINERS.into(),
                        self.created.iter().cloned().collect::<Vec<_>>().join(";"),
                    ),
                ],
            },
            Node {
                suffix: "DefaultIcon",
                children: 0,
                values: vec![("".into(), icon.clone())],
            },
            Node {
                suffix: "shell",
                children: 1,
                values: vec![],
            },
            Node {
                suffix: r"shell\open",
                children: 1,
                values: vec![],
            },
            Node {
                suffix: r"shell\open\command",
                children: 0,
                values: vec![("".into(), format!(r#""{}" --archive "%1""#, self.exe))],
            },
            Node {
                suffix: CAPABILITIES,
                children: 1,
                values: vec![
                    ("ApplicationName".into(), APP.into()),
                    ("ApplicationDescription".into(), description),
                    ("ApplicationIcon".into(), icon),
                ],
            },
            Node {
                suffix: TYPES,
                children: 0,
                values: self
                    .formats
                    .iter()
                    .map(|ext| (format!(".{ext}"), PROG_ID.into()))
                    .collect(),
            },
        ];
        if self.created.contains(APP_CLASS) {
            nodes.extend([
                Node {
                    suffix: APP_CLASS,
                    children: 2,
                    values: vec![
                        (OWNER.into(), ID.into()),
                        ("FriendlyAppName".into(), APP.into()),
                    ],
                },
                Node {
                    suffix: SUPPORTED,
                    children: 0,
                    values: self
                        .formats
                        .iter()
                        .map(|ext| (format!(".{ext}"), String::new()))
                        .collect(),
                },
                Node {
                    suffix: r"Applications\FileSkiff.exe\shell",
                    children: 1,
                    values: vec![],
                },
                Node {
                    suffix: r"Applications\FileSkiff.exe\shell\open",
                    children: 1,
                    values: vec![],
                },
                Node {
                    suffix: OPEN,
                    children: 0,
                    values: vec![("".into(), format!(r#""{}" --archive "%1""#, self.exe))],
                },
            ]);
        }
        nodes
    }
}

struct Registry<'a>(&'a str);
const USER: Registry<'static> = Registry("Software");

impl Registry<'_> {
    fn path(&self, key: &str) -> String {
        format!(r"{}\{key}", self.0)
    }
    fn node(&self, suffix: &str) -> String {
        if suffix.starts_with(APP_CLASS) {
            return self.path(&format!(r"Classes\{suffix}"));
        }
        let base = self.path(&format!(r"Classes\{PROG_ID}"));
        if suffix.is_empty() {
            base
        } else {
            format!(r"{base}\{suffix}")
        }
    }

    fn snapshot(&self, tx: Option<&Transaction>) -> Result<Option<Registration>> {
        let registered = Key::open(&self.path(REGISTERED), tx)?
            .map(|key| key.matches(APP, &self.node(CAPABILITIES)))
            .transpose()?
            .flatten();
        let Some(root) = Key::open(&self.node(""), tx)? else {
            if registered.is_some() {
                return Err(conflict());
            }
            return Ok(None);
        };
        if registered != Some(true) || root.matches(OWNER, ID)? != Some(true) {
            return Err(conflict());
        }
        let exe = root.read(EXECUTABLE)?.ok_or_else(conflict)?;
        let created = root
            .read(CONTAINERS)?
            .ok_or_else(conflict)?
            .split(';')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();
        let types = Key::open(&self.node(TYPES), tx)?.ok_or_else(conflict)?;
        let mut formats = Vec::new();
        for &ext in FORMATS {
            match types.matches(&format!(".{ext}"), PROG_ID)? {
                None => continue,
                Some(false) => return Err(conflict()),
                Some(true) => (),
            }
            formats.push(ext);
        }
        if formats.is_empty()
            || created
                .iter()
                .any(|k| !matches!(k.as_str(), REGISTERED | APPS | APP_CLASS))
            || (created.contains(APPS) && !created.contains(APP_CLASS))
        {
            return Err(conflict());
        }
        let current = Registration {
            exe,
            formats,
            created,
        };
        for node in current.nodes() {
            let key = Key::open(&self.node(node.suffix), tx)?.ok_or_else(conflict)?;
            if key.counts()? != (node.children, node.values.len() as u32) {
                return Err(conflict());
            }
            for (name, value) in node.values {
                if key.matches(&name, &value)? != Some(true) {
                    return Err(conflict());
                }
            }
        }
        Ok(Some(current))
    }

    fn require(&self, key: &str, created: &mut BTreeSet<String>, tx: &Transaction) -> Result<Key> {
        let path = self.path(key);
        if let Some(key) = Key::open(&path, Some(tx))? {
            return Ok(key);
        }
        let new = Key::create_new(&path, tx)?.ok_or_else(conflict)?;
        created.insert(key.to_owned());
        Ok(new)
    }

    fn release(&self, key: &str, created: &mut BTreeSet<String>, tx: &Transaction) -> Result<()> {
        if created.remove(key) {
            let path = self.path(key);
            let counts = Key::open(&path, Some(tx))?.ok_or_else(conflict)?.counts()?;
            if counts == (0, 0) {
                Key::delete(&path, tx)?;
            }
        }
        Ok(())
    }

    fn remove_value(&self, path: &str, name: &str, tx: &Transaction) -> Result<()> {
        let key = Key::open(path, Some(tx))?.ok_or_else(conflict)?;
        check(unsafe { RegDeleteValueW(key.0, wide(name).as_ptr()) })
    }

    // Upgrade, settings and uninstall use the same shape/owner verification.
    // Recheck in the caller's transaction before changing even a single value.
    fn stage(
        &self,
        expected: Option<&Registration>,
        exe: &str,
        formats: Vec<&'static str>,
        tx: &Transaction,
    ) -> Result<()> {
        if self.snapshot(Some(tx))?.as_ref() != expected {
            return Err(conflict());
        }
        let mut created = BTreeSet::new();
        if let Some(previous) = expected {
            created = previous.created.clone();
            for &ext in &previous.formats {
                if !formats.is_empty() && !formats.contains(&ext) {
                    self.remove_value(&self.node(TYPES), &format!(".{ext}"), tx)?;
                    if created.contains(APP_CLASS) {
                        self.remove_value(&self.node(SUPPORTED), &format!(".{ext}"), tx)?;
                    }
                }
            }
            if formats.is_empty() {
                self.remove_value(&self.path(REGISTERED), APP, tx)?;
                self.release(REGISTERED, &mut created, tx)?;
                for node in previous.nodes().iter().rev() {
                    Key::delete(&self.node(node.suffix), tx)?;
                }
                self.release(APPS, &mut created, tx)?;
                return Ok(());
            }
        }
        if formats.is_empty() {
            return Ok(());
        }
        if expected.is_none() {
            let apps = self.require(REGISTERED, &mut created, tx)?;
            apps.set(APP, &self.node(CAPABILITIES))?;
            if Key::open(&self.node(APP_CLASS), Some(tx))?.is_none() {
                self.require(APPS, &mut created, tx)?;
                created.insert(APP_CLASS.into());
            }
        }
        let next = Registration {
            exe: exe.into(),
            formats,
            created,
        };
        for node in next.nodes() {
            let path = self.node(node.suffix);
            let key = if expected.is_some() {
                Key::open(&path, Some(tx))?
            } else {
                Key::create_new(&path, tx)?
            }
            .ok_or_else(conflict)?;
            for (name, value) in node.values {
                key.set(&name, &value)?;
            }
        }
        Ok(())
    }
}

fn defaults(formats: &[&'static str], owns_application: bool) -> Vec<&'static str> {
    formats
        .iter()
        .copied()
        .filter(|ext| default_handler(ext, owns_application))
        .collect()
}

pub(crate) fn status() -> Result<Value> {
    let exe = application()?;
    let (formats, owns_application, conflict) = match USER.snapshot(None) {
        Ok(None) => (vec![], false, false),
        Ok(Some(current)) if current.exe == exe => {
            (current.formats, current.created.contains(APP_CLASS), false)
        }
        _ => (vec![], false, true),
    };
    Ok(
        json!({"enabled":!formats.is_empty(),"formats":formats,"defaults":defaults(&formats,owns_application),"conflict":conflict}),
    )
}

pub(crate) fn set(formats: &[String]) -> Result<Value> {
    let exe = application()?;
    let requested = normalize(formats)?;
    let old = USER.snapshot(None)?;
    if let Some(reg) = &old {
        if reg.exe != exe {
            return Err(conflict());
        }
        if defaults(&reg.formats, reg.created.contains(APP_CLASS))
            .iter()
            .any(|ext| !requested.contains(ext))
        {
            return Err(t(
                "请先在 Windows 默认应用中为这些格式选择其他应用，再取消关联。",
                "Choose another default app for these formats in Windows before removing the association.",
            ).into());
        }
    }
    if old.as_ref().map_or(&[][..], |r| r.formats.as_slice()) != requested.as_slice() {
        let tx = Transaction::begin()?;
        USER.stage(old.as_ref(), &exe, requested, &tx)?;
        tx.commit()?;
        notify();
    }
    status()
}

pub(crate) fn open_settings() -> Result<()> {
    let uri = if USER.snapshot(None).is_ok_and(|reg| reg.is_some()) {
        "ms-settings:defaultapps?registeredAppUser=FileSkiff"
    } else {
        "ms-settings:defaultapps"
    };
    crate::files::shell_open(OsStr::new(uri), None)
}

pub(crate) struct Upgrade(Registration);

impl Upgrade {
    pub(crate) fn for_package(path: &Path) -> Result<Option<Self>> {
        let exe = path.to_str().ok_or_else(conflict)?;
        Ok(USER
            .snapshot(None)
            .ok()
            .flatten()
            .filter(|reg| reg.exe == exe)
            .map(Self))
    }
    pub(crate) fn stage(&self, next: &Path, tx: &Transaction) -> Result<()> {
        USER.stage(
            Some(&self.0),
            next.to_str().ok_or_else(conflict)?,
            self.0.formats.clone(),
            tx,
        )
    }
}

#[derive(Clone)]
pub(crate) struct Cleanup(Registration);
pub(crate) fn cleanup(path: &Path) -> Result<(Option<Cleanup>, bool)> {
    let exe = path.to_str().ok_or_else(conflict)?;
    Ok(match USER.snapshot(None) {
        Ok(None) => (None, false),
        Ok(Some(reg)) if reg.exe == exe => (Some(Cleanup(reg)), false),
        _ => (None, true),
    })
}

impl Cleanup {
    pub(crate) fn stage(&self, tx: &Transaction) -> Result<()> {
        USER.stage(Some(&self.0), &self.0.exe, vec![], tx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\程序 Files\FileSkiff.exe";
    const NEXT: &str = r"C:\程序 Files\FileSkiff 2.exe";

    // Use real registry transactions against a throw-away, non-Shell root.
    // Never commit or publish an association notification from the test.
    fn isolated(run: impl FnOnce(&Registry<'_>, &Transaction)) {
        let root = format!(
            r"Software\FileSkiff.Archive.Test.{:016x}",
            getrandom::u64().unwrap()
        );
        let tx = Transaction::begin().unwrap();
        drop(Key::create_new(&root, &tx).unwrap().unwrap());
        let reg = Registry(&root);
        drop(Key::create_new(&reg.path("Classes"), &tx).unwrap().unwrap());
        run(&reg, &tx);
        drop(tx);
        assert!(Key::open(&root, None).unwrap().is_none());
    }

    fn create(reg: &Registry<'_>, name: &str, tx: &Transaction) -> Key {
        Key::create_new(&reg.path(name), tx).unwrap().unwrap()
    }

    fn value(path: &str, name: &str, tx: &Transaction) -> Option<String> {
        Key::open(path, Some(tx)).unwrap()?.read(name).unwrap()
    }

    #[test]
    fn accepts_only_the_archive_format_allowlist() {
        let formats = normalize(&["7z".into(), "zip".into(), "7z".into()]).unwrap();
        assert_eq!(formats, ["zip", "7z"]);
        for ext in FORMATS {
            assert!(crate::archive::Format::of(Path::new(&format!("sample.{ext}"))).is_some());
        }
        for unknown in ["", "exe", "dll", "*", r"zip\shell", "zip\0"] {
            assert!(normalize(&[unknown.into()]).is_err());
        }
    }

    #[test]
    fn register_edit_upgrade_and_remove_preserve_system_defaults_and_other_apps() {
        isolated(|reg, tx| {
            let apps = reg.path(REGISTERED);
            let zip = r"Classes\.zip";
            let cmd = reg.node(r"shell\open\command");
            create(reg, REGISTERED, tx)
                .set("OtherApp", "untouched")
                .unwrap();
            create(reg, zip, tx).set("", "CompressedFolder").unwrap();
            reg.stage(None, EXE, vec!["zip", "7z"], tx).unwrap();
            let before = reg.snapshot(Some(tx)).unwrap().unwrap();
            assert_eq!(before.formats, ["zip", "7z"]);
            assert_eq!(
                value(&cmd, "", tx).unwrap(),
                r#""C:\程序 Files\FileSkiff.exe" --archive "%1""#
            );
            assert_eq!(value(&apps, APP, tx).unwrap(), reg.node(CAPABILITIES));
            assert_eq!(value(&reg.node(SUPPORTED), ".zip", tx).unwrap(), "");
            assert_eq!(value(&reg.node(SUPPORTED), ".7z", tx).unwrap(), "");
            assert_eq!(value(&reg.node(OPEN), "", tx), value(&cmd, "", tx));
            assert_eq!(
                Key::open(&reg.path(zip), Some(tx))
                    .unwrap()
                    .unwrap()
                    .counts()
                    .unwrap(),
                (0, 1)
            );
            assert!(
                Key::open(&reg.path(r"Classes\.7z"), Some(tx))
                    .unwrap()
                    .is_none()
            );
            reg.stage(Some(&before), NEXT, vec!["zip", "rar"], tx)
                .unwrap();
            let after = reg.snapshot(Some(tx)).unwrap().unwrap();
            assert_eq!(after.formats, ["zip", "rar"]);
            assert_eq!(after.exe, NEXT);
            assert_eq!(
                value(&cmd, "", tx).unwrap(),
                format!(r#""{NEXT}" --archive "%1""#)
            );
            assert_eq!(value(&reg.node(OPEN), "", tx), value(&cmd, "", tx));
            assert_eq!(value(&reg.node(SUPPORTED), ".7z", tx), None);
            assert_eq!(value(&reg.node(SUPPORTED), ".rar", tx).unwrap(), "");
            assert!(
                Key::open(&reg.path(r"Classes\.rar"), Some(tx))
                    .unwrap()
                    .is_none()
            );
            assert!(reg.stage(Some(&before), EXE, vec![], tx).is_err());
            reg.stage(Some(&after), NEXT, vec![], tx).unwrap();
            assert_eq!(reg.snapshot(Some(tx)).unwrap(), None);
            assert_eq!(value(&apps, APP, tx), None);
            assert_eq!(value(&apps, "OtherApp", tx).unwrap(), "untouched");
            assert_eq!(value(&reg.path(zip), "", tx).unwrap(), "CompressedFolder");
            assert!(Key::open(&reg.path(APPS), Some(tx)).unwrap().is_none());
        });
    }

    #[test]
    fn never_adopt_a_manual_open_with_registration() {
        isolated(|reg, tx| {
            drop(create(reg, APPS, tx));
            create(reg, r"Classes\Applications\FileSkiff.exe", tx)
                .set("", "manual")
                .unwrap();
            reg.stage(None, EXE, FORMATS.to_vec(), tx).unwrap();
            let current = reg.snapshot(Some(tx)).unwrap().unwrap();
            assert!(!current.created.contains(APP_CLASS));
            assert!(Key::open(&reg.node(SUPPORTED), Some(tx)).unwrap().is_none());
            reg.stage(Some(&current), EXE, vec![], tx).unwrap();
            assert_eq!(value(&reg.node(APP_CLASS), "", tx).unwrap(), "manual");
            assert!(
                Key::open(&reg.path(REGISTERED), Some(tx))
                    .unwrap()
                    .is_none()
            );
        });
        isolated(|reg, tx| {
            reg.stage(None, EXE, vec!["zip"], tx).unwrap();
            let current = reg.snapshot(Some(tx)).unwrap().unwrap();
            Key::open(&reg.node(OPEN), Some(tx))
                .unwrap()
                .unwrap()
                .set("", "custom")
                .unwrap();
            assert!(reg.stage(Some(&current), EXE, vec![], tx).is_err());
            assert_eq!(value(&reg.node(OPEN), "", tx).unwrap(), "custom");
        });
    }

    #[test]
    fn preserve_foreign_or_customized_registration() {
        isolated(|reg, tx| {
            create(reg, REGISTERED, tx)
                .set(APP, "another application")
                .unwrap();
            assert!(reg.stage(None, EXE, vec!["zip"], tx).is_err());
            assert_eq!(
                value(&reg.path(REGISTERED), APP, tx).unwrap(),
                "another application"
            );
        });
        isolated(|reg, tx| {
            reg.stage(None, EXE, vec!["7z"], tx).unwrap();
            let previous = reg.snapshot(Some(tx)).unwrap().unwrap();
            let cmd = reg.node(r"shell\open\command");
            Key::open(&cmd, Some(tx))
                .unwrap()
                .unwrap()
                .set("", "other app")
                .unwrap();
            assert!(reg.stage(Some(&previous), NEXT, vec!["7z"], tx).is_err());
            assert!(reg.stage(Some(&previous), EXE, vec![], tx).is_err());
            assert_eq!(value(&cmd, "", tx).unwrap(), "other app");
        });
    }
}
