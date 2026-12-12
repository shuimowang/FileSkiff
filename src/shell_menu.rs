//! Opt-in, per-user Explorer verbs. Never change the default verb or any
//! association. Register the three locations together in a single transaction.
use crate::i18n::t;
use crate::user_registry::{Key, Transaction, check, failure, wide};
use serde_json::{Value, json};
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
    System::Registry::{
        HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_CREATED_NEW_KEY, REG_OPTION_NON_VOLATILE,
        REG_SZ, RegCreateKeyTransactedW, RegDeleteKeyTransactedW, RegQueryInfoKeyW,
        RegQueryValueExW, RegSetValueExW,
    },
    UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify},
};

type Result<T> = std::result::Result<T, String>;

const CLASSES: &str = r"Software\Classes";
const TARGETS: [(&str, &str); 3] = [
    (r"Directory\Background", "%V"),
    ("Directory", "%1"),
    ("Drive", "%1"),
];
const OWNER: &str = "FileSkiff.Owner";
const ID: &str = "{81ED5C67-EE93-4EF1-AC90-7C07D74B291B}";

fn conflict() -> String {
    t(
        "同名右键项含其他程序的内容，未作更改。",
        "A matching menu entry contains data from another application. No changes were made.",
    )
    .into()
}

impl Key {
    fn create(path: &str, tx: &Transaction) -> Result<Self> {
        let mut key = null_mut();
        let mut disposition = 0;
        check(unsafe {
            RegCreateKeyTransactedW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE,
                null(),
                &mut key,
                &mut disposition,
                tx.0,
                null(),
            )
        })?;
        let key = Self(key);
        if disposition != REG_CREATED_NEW_KEY {
            return Err(conflict());
        }
        key.set(OWNER, ID)?;
        Ok(key)
    }

    fn delete(path: &str, tx: &Transaction) -> Result<()> {
        // No recursive deletion. The transaction fails if any children remain.
        check(unsafe {
            RegDeleteKeyTransactedW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, 0, tx.0, null())
        })
    }

    fn set(&self, name: &str, value: &str) -> Result<()> {
        let data = wide(value);
        check(unsafe {
            RegSetValueExW(
                self.0,
                wide(name).as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        })
    }

    // Compare typed, NUL-terminated bytes without allocating a buffer sized
    // by an unknown registry value. None means the value does not exist.
    fn matches(&self, name: &str, value: &str) -> Result<Option<bool>> {
        let expected = wide(value);
        let mut data = vec![0u16; expected.len()];
        let mut size = (data.len() * 2) as u32;
        let mut kind = 0;
        let result = unsafe {
            RegQueryValueExW(
                self.0,
                wide(name).as_ptr(),
                null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        match result {
            ERROR_FILE_NOT_FOUND => Ok(None),
            ERROR_MORE_DATA => Ok(Some(false)),
            ERROR_SUCCESS => Ok(Some(
                kind == REG_SZ && size as usize == expected.len() * 2 && data == expected,
            )),
            _ => Err(failure(io::Error::from_raw_os_error(result as i32))),
        }
    }

    fn inspect(&self, expected: &[(&str, &str)], children: u32) -> Result<Entry> {
        if self.matches(OWNER, ID)? != Some(true) {
            return Ok(Entry::Conflict);
        }
        let mut names = 1;
        let mut current = true;
        for &(name, value) in expected {
            let matched = self.matches(name, value)?;
            names += u32::from(matched.is_some());
            current &= matched == Some(true);
        }
        let mut subkeys = 0;
        let mut values = 0;
        check(unsafe {
            RegQueryInfoKeyW(
                self.0,
                null_mut(),
                null_mut(),
                null(),
                &mut subkeys,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        })?;
        Ok(if subkeys != children || values != names {
            Entry::Conflict
        } else if current {
            Entry::Current
        } else {
            Entry::Stale
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Missing,
    Current,
    Stale,
    Conflict,
}

struct Menu<'a> {
    root: &'a str,
    exe: &'a str,
}

impl Menu<'_> {
    fn path(&self, class: &str) -> String {
        format!(r"{}\{class}\shell\FileSkiff.OpenHere", self.root)
    }

    fn command(&self, argument: &str) -> String {
        // A drive root ends in a backslash. A final dot prevents that slash
        // from escaping the closing quote when Windows parses the arguments.
        format!(r#""{}" --open "{argument}\.""#, self.exe)
    }

    fn entry(
        &self,
        class: &str,
        argument: &str,
        change: Option<(&Transaction, bool)>,
    ) -> Result<Entry> {
        let path = self.path(class);
        let child = format!(r"{path}\command");
        let tx = change.map(|(tx, _)| tx);
        let label = t("用青屿打开此目录", "Open in FileSkiff");
        let icon = format!(r#""{}",0"#, self.exe);
        // Even on a class without an explicit default, this verb is opt-in.
        let fields = [
            ("MUIVerb", label),
            ("Icon", icon.as_str()),
            ("NeverDefault", ""),
        ];
        let command = self.command(argument);
        let verb = Key::open(&path, tx)?;
        let cmd = if verb.is_some() {
            Key::open(&child, tx)?
        } else {
            None
        };
        let state = if let Some(key) = &verb {
            let parent = key.inspect(&fields, u32::from(cmd.is_some()))?;
            let subkey = match &cmd {
                Some(key) => key.inspect(&[("", &command)], 0)?,
                None => Entry::Stale,
            };
            match (parent, subkey) {
                (Entry::Conflict, _) | (_, Entry::Conflict) => Entry::Conflict,
                (Entry::Current, Entry::Current) => Entry::Current,
                _ => Entry::Stale,
            }
        } else {
            Entry::Missing
        };
        let Some((tx, enable)) = change else {
            return Ok(state);
        };
        if state == Entry::Conflict {
            return Err(conflict());
        }
        if enable && state != Entry::Current {
            let key = match verb {
                Some(key) => key,
                None => Key::create(&path, tx)?,
            };
            for (name, value) in fields {
                key.set(name, value)?;
            }
            let key = match cmd {
                Some(key) => key,
                None => Key::create(&child, tx)?,
            };
            key.set("", &command)?;
        } else if !enable && state != Entry::Missing {
            drop(verb);
            if cmd.is_some() {
                drop(cmd);
                Key::delete(&child, tx)?;
            }
            Key::delete(&path, tx)?;
        }
        Ok(state)
    }

    fn status(&self) -> Result<Value> {
        let mut owned = 0;
        let mut stale = false;
        let mut conflict = false;
        for (class, arg) in TARGETS {
            let state = self.entry(class, arg, None)?;
            owned += usize::from(matches!(state, Entry::Current | Entry::Stale));
            stale |= state == Entry::Stale;
            conflict |= state == Entry::Conflict;
        }
        Ok(json!({
            "enabled": owned == TARGETS.len(), "partial": owned > 0 && owned < TARGETS.len(),
            "stale": stale, "conflict": conflict,
        }))
    }

    fn update(&self, enable: bool) -> Result<bool> {
        let tx = Transaction::begin()?;
        let mut changed = false;
        for (class, arg) in TARGETS {
            let state = self.entry(class, arg, Some((&tx, enable)))?;
            changed |= state
                != if enable {
                    Entry::Current
                } else {
                    Entry::Missing
                };
        }
        tx.commit()?;
        Ok(changed)
    }
}

fn application() -> Result<String> {
    let path = std::env::current_exe().map_err(failure)?;
    path.into_os_string().into_string().map_err(|_| {
        t(
            "无法读取青屿的程序路径。",
            "Cannot read the FileSkiff executable path.",
        )
        .into()
    })
}

pub fn status() -> Result<Value> {
    let exe = application()?;
    Menu {
        root: CLASSES,
        exe: &exe,
    }
    .status()
}

pub fn set(enabled: bool) -> Result<Value> {
    let exe = application()?;
    let menu = Menu {
        root: CLASSES,
        exe: &exe,
    };
    if menu.update(enabled)? {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
    }
    menu.status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Foundation::LocalFree, System::Registry::RegDeleteTreeW, UI::Shell::CommandLineToArgvW,
    };

    const EXE: &str = r"C:\应用 程序\FileSkiff.exe";
    const TEST_PREFIX: &str = r"Software\FileSkiff.ShellMenu.Test.";

    // No real Explorer keys, no shell notifications, no registry redirection.
    struct Scratch(String);
    impl Scratch {
        fn new() -> Self {
            let path = format!("{TEST_PREFIX}{:016x}", getrandom::u64().unwrap());
            let tx = Transaction::begin().unwrap();
            drop(Key::create(&path, &tx).unwrap());
            tx.commit().unwrap();
            Self(path)
        }

        fn menu(&self) -> Menu<'_> {
            Menu {
                root: &self.0,
                exe: EXE,
            }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let key = Key::open(&self.0, None).unwrap().unwrap();
            assert!(self.0.starts_with(TEST_PREFIX));
            assert_eq!(key.matches(OWNER, ID).unwrap(), Some(true));
            drop(key);
            assert_eq!(
                unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(&self.0).as_ptr()) },
                ERROR_SUCCESS
            );
            assert!(Key::open(&self.0, None).unwrap().is_none());
        }
    }

    #[test]
    fn register_repair_move_and_remove() {
        let scratch = Scratch::new();
        let menu = scratch.menu();
        let initial = menu.status().unwrap();
        assert_eq!(
            initial,
            json!({"enabled":false,"partial":false,"stale":false,"conflict":false})
        );
        assert!(!menu.update(false).unwrap());
        let tx = Transaction::begin().unwrap();
        menu.entry("Drive", "%1", Some((&tx, true))).unwrap();
        tx.commit().unwrap();
        assert_eq!(menu.status().unwrap()["partial"], true);
        assert!(menu.update(true).unwrap());
        assert!(!menu.update(true).unwrap());
        let registered = menu.status().unwrap();
        assert_eq!(registered["enabled"], true);
        assert_eq!(registered["stale"], false);
        let moved = Menu {
            root: &scratch.0,
            exe: r"D:\Move & Test\新版本.exe",
        };
        assert_eq!(moved.status().unwrap()["stale"], true);
        assert_eq!(menu.status().unwrap(), registered);
        assert!(moved.update(true).unwrap());
        assert_eq!(moved.status().unwrap(), registered);
        assert!(moved.update(false).unwrap());
        assert_eq!(moved.status().unwrap(), initial);
        assert!(!moved.update(false).unwrap());
    }

    #[test]
    fn repair_label_and_missing_command_without_changing_existing_default() {
        let scratch = Scratch::new();
        let menu = scratch.menu();
        let shell = format!(r"{}\Drive\shell", scratch.0);
        let tx = Transaction::begin().unwrap();
        Key::create(&shell, &tx)
            .unwrap()
            .set("", "existing")
            .unwrap();
        tx.commit().unwrap();
        assert!(menu.update(true).unwrap());
        let path = menu.path("Drive");
        let tx = Transaction::begin().unwrap();
        Key::open(&path, Some(&tx))
            .unwrap()
            .unwrap()
            .set("MUIVerb", "Old label")
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(menu.status().unwrap()["stale"], true);
        assert!(menu.update(true).unwrap());
        let tx = Transaction::begin().unwrap();
        Key::delete(&format!(r"{path}\command"), &tx).unwrap();
        tx.commit().unwrap();
        assert_eq!(menu.status().unwrap()["stale"], true);
        assert!(menu.update(true).unwrap());
        assert_eq!(menu.status().unwrap()["stale"], false);
        assert_eq!(
            Key::open(&path, None)
                .unwrap()
                .unwrap()
                .matches("NeverDefault", "")
                .unwrap(),
            Some(true)
        );
        assert!(menu.update(false).unwrap());
        assert_eq!(
            Key::open(&shell, None)
                .unwrap()
                .unwrap()
                .matches("", "existing")
                .unwrap(),
            Some(true)
        );
    }

    #[test]
    fn conflict_on_last_verb_rolls_back_all_earlier_changes() {
        let scratch = Scratch::new();
        let menu = scratch.menu();
        let drive = menu.path("Drive");
        let tx = Transaction::begin().unwrap();
        Key::create(&drive, &tx)
            .unwrap()
            .set(OWNER, "OtherApp")
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(menu.status().unwrap()["conflict"], true);
        assert!(menu.update(true).is_err());
        assert!(Key::open(&menu.path("Directory"), None).unwrap().is_none());
        assert!(
            Key::open(&menu.path(r"Directory\Background"), None)
                .unwrap()
                .is_none()
        );
        assert!(menu.update(false).is_err());
        assert_eq!(
            Key::open(&drive, None)
                .unwrap()
                .unwrap()
                .matches(OWNER, "OtherApp")
                .unwrap(),
            Some(true)
        );
    }

    #[test]
    fn unknown_command_values_prevent_uninstall_and_relocation() {
        let scratch = Scratch::new();
        let menu = scratch.menu();
        menu.update(true).unwrap();
        let path = format!(r"{}\command", menu.path("Drive"));
        let tx = Transaction::begin().unwrap();
        Key::open(&path, Some(&tx))
            .unwrap()
            .unwrap()
            .set("OtherValue", "retain")
            .unwrap();
        tx.commit().unwrap();
        assert!(menu.update(false).is_err());
        assert_eq!(menu.status().unwrap()["partial"], true);
        assert!(menu.update(true).is_err());
        assert_eq!(
            Key::open(&path, None)
                .unwrap()
                .unwrap()
                .matches("OtherValue", "retain")
                .unwrap(),
            Some(true)
        );
    }

    #[test]
    fn explorer_command_quoting_including_drive_roots() {
        let menu = Menu { root: "", exe: EXE };
        for (_, arg) in TARGETS {
            for path in [r"C:\", r"D:\工作 & 暂存", r"\\server\shared folder\"] {
                let command = wide(&menu.command(arg).replace(arg, path));
                let mut count = 0;
                unsafe {
                    let argv = CommandLineToArgvW(command.as_ptr(), &mut count);
                    assert!(!argv.is_null());
                    assert_eq!(count, 3);
                    for (i, expected) in [EXE, "--open", &format!(r"{path}\.")]
                        .into_iter()
                        .enumerate()
                    {
                        let mut p = *argv.add(i);
                        for unit in wide(expected) {
                            assert_eq!(*p, unit);
                            p = p.add(1);
                        }
                    }
                    LocalFree(argv.cast());
                }
            }
        }
    }
}
