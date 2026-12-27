//! Explicit, per-user opening of filesystem directories. This is independent
//! of FileSkiff's optional context menu and of the Win+E shortcut.
//! Never replace a registered handler or edit the generic Folder class.
use super::{CLASSES, Entry, ID, Key, OWNER, Result, Transaction, notify, t};
use crate::{
    packages::desktop::{launcher, owned_launcher},
    user_registry::{check, wide},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::ERROR_FILE_NOT_FOUND,
    System::Registry::{
        HKEY_LOCAL_MACHINE, KEY_READ, REG_OPTION_OPEN_LINK, RegDeleteValueW, RegOpenKeyExW,
    },
};

const SHELL: &str = r"Directory\shell";
const OPEN: &str = r"Directory\shell\open";
const COMMAND: &str = r"Directory\shell\open\command";
const TARGET: &str = "FileSkiff.Executable";
const CREATED: &str = "FileSkiff.Created";
const DEFAULT_VERB: &str = "FileSkiff.DefaultVerb";
const VERB: &str = "open";
const PARENTS: [&str; 2] = ["Directory", SHELL];

fn conflict() -> String {
    t(
        "已有其他程序设置了文件夹的打开方式，未作更改。",
        "Another app manages folder opening. No changes were made.",
    )
    .into()
}

fn checked(path: &Path) -> Result<&str> {
    let exe = path.to_str().ok_or_else(conflict)?;
    if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)|std::path::Prefix::VerbatimDisk(_)))
        || !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        || exe.contains(['"', '\r', '\n', '\0'])
    {
        return Err(conflict());
    }
    Ok(exe)
}

fn target() -> Result<PathBuf> {
    launcher(None).ok_or_else(conflict)
}

fn command(exe: &str) -> String {
    format!(r#""{exe}" --fileskiff-browse "%1\.""#)
}

fn legacy_command(exe: &str) -> String {
    format!(r#""{exe}" --reuse --open "%1\.""#)
}

struct Registry<'a> {
    root: &'a str,
    #[cfg(test)]
    machine_root: Option<&'a str>,
}

const USER: Registry<'static> = Registry {
    root: CLASSES,
    #[cfg(test)]
    machine_root: None,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Registration {
    target: PathBuf,
    delegated: bool,
    // .102 registered an explicit verb only. Even if someone subsequently
    // picked "open", the .102 registration never owned that default.
    owns_default: bool,
    // A bit marks a shared container we had to create. No previous
    // association data is captured. Only empty containers may be removed.
    created: u8,
}

impl Registry<'_> {
    fn path(&self, suffix: &str) -> String {
        format!(r"{}\{suffix}", self.root)
    }

    fn key(&self, suffix: &str, tx: Option<&Transaction>) -> Result<Option<Key>> {
        Key::open(&self.path(suffix), tx)
    }

    fn machine(&self, suffix: &str, _tx: Option<&Transaction>) -> Result<Option<Key>> {
        #[cfg(test)]
        if let Some(root) = self.machine_root {
            return Key::open(&format!(r"{root}\{suffix}"), _tx);
        }
        let mut h = null_mut();
        let code = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                wide(&format!(r"{CLASSES}\{suffix}")).as_ptr(),
                REG_OPTION_OPEN_LINK,
                KEY_READ,
                &mut h,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code)?;
        Ok(Some(Key(h)))
    }

    fn other_handler(&self, tx: Option<&Transaction>) -> Result<bool> {
        // The standard machine-level Directory default is "none". Do not
        // change it, or shadow another installation's machine-wide verb.
        if let Some(key) = self.machine(SHELL, tx)?
            && let Some(name) = key.read("")?
            && !name.is_empty()
            && !name.eq_ignore_ascii_case("none")
        {
            return Ok(true);
        }
        if self.machine(OPEN, tx)?.is_some() {
            return Ok(true);
        }
        if let Some(key) = self.key(r"Folder\shell", tx)?
            && key.matches("", "")?.is_some()
        {
            return Ok(true);
        }
        for verb in ["open", "explore", "opennewwindow", "opennewtab"] {
            if self.key(&format!(r"Folder\shell\{verb}"), tx)?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // Only the exact REG_SZ we wrote together with a validated browse
    // command counts as ours. Empty or differently typed values are foreign.
    fn default_verb(&self, tx: Option<&Transaction>) -> Result<Option<bool>> {
        match self.key(SHELL, tx)? {
            Some(k) => k.matches("", VERB),
            None => Ok(None),
        }
    }

    fn registered(&self, tx: Option<&Transaction>) -> Result<Option<Registration>> {
        let Some(verb) = self.key(OPEN, tx)? else {
            return Ok(None);
        };
        let exe = verb.read(TARGET)?.ok_or_else(conflict)?;
        checked(Path::new(&exe))?;
        let created = verb.read(CREATED)?.ok_or_else(conflict)?;
        let bits = created.parse::<u8>().map_err(|_| conflict())?;
        if bits >= 1 << PARENTS.len() || bits.to_string() != created {
            return Err(conflict());
        }
        let cmd = self.key(COMMAND, tx)?.ok_or_else(conflict)?;
        let mut fields = vec![(TARGET, exe.as_str()), (CREATED, created.as_str())];
        let owns_default = match verb.matches(DEFAULT_VERB, VERB)? {
            Some(true) => true,
            None => false,
            Some(false) => return Err(conflict()),
        };
        let expected = if owns_default {
            fields.push((DEFAULT_VERB, VERB));
            command(&exe)
        } else {
            legacy_command(&exe)
        };
        let mut command_fields = vec![("", expected.as_str())];
        let delegated = match cmd.matches("DelegateExecute", super::admin::CLASS)? {
            None => false,
            Some(true) if owns_default => {
                command_fields.push(("DelegateExecute", super::admin::CLASS));
                true
            }
            _ => return Err(conflict()),
        };
        if verb.inspect(&fields, 1)? != Entry::Current
            || cmd.inspect(&command_fields, 0)? != Entry::Current
        {
            return Err(conflict());
        }
        Ok(Some(Registration {
            target: exe.into(),
            delegated,
            owns_default,
            created: bits,
        }))
    }

    fn status(&self, exe: &Path, tx: Option<&Transaction>) -> Result<Value> {
        checked(exe)?;
        let current = self.registered(tx);
        let default = self.default_verb(tx)?;
        let owned = default == Some(true) && matches!(&current, Ok(Some(reg)) if reg.owns_default);
        let blocked = self.other_handler(tx)? || (default.is_some() && !owned);
        let (enabled, stale, conflict) = match current {
            // Offer the existing repair/remove controls for a legacy verb.
            // A read-only status query never opts the user into a new action.
            Ok(Some(own)) if own.target == exe && !owned && !blocked => (false, true, false),
            Ok(Some(own)) if own.target == exe => (owned, false, blocked),
            Ok(Some(own)) if own.target.try_exists().is_ok_and(|present| !present) => {
                (false, true, blocked)
            }
            Ok(None) => (false, false, blocked),
            _ => (false, false, true),
        };
        Ok(json!({"enabled":enabled,"stale":stale,"conflict":conflict}))
    }

    fn stage_enable(&self, exe: &Path, tx: &Transaction) -> Result<bool> {
        let target = checked(exe)?;
        if self.other_handler(Some(tx))? {
            return Err(conflict());
        }
        let current = self.registered(Some(tx))?;
        let default = self.default_verb(Some(tx))?;
        if default.is_some()
            && !(default == Some(true) && current.as_ref().is_some_and(|reg| reg.owns_default))
        {
            return Err(conflict());
        }
        if let Some(current) = current {
            if current.target == exe && default == Some(true) {
                return Ok(false);
            }
            if current.target != exe && !current.target.try_exists().is_ok_and(|present| !present) {
                return Err(conflict());
            }
            let verb = self.key(OPEN, Some(tx))?.ok_or_else(conflict)?;
            verb.set(TARGET, target)?;
            verb.set(DEFAULT_VERB, VERB)?;
            self.key(COMMAND, Some(tx))?
                .ok_or_else(conflict)?
                .set("", &command(target))?;
        } else {
            let mut created = 0u8;
            for (index, suffix) in PARENTS.iter().enumerate() {
                if self.key(suffix, Some(tx))?.is_none() {
                    Key::create_new(&self.path(suffix), tx)?.ok_or_else(conflict)?;
                    created |= 1 << index;
                }
            }
            let verb = Key::create(&self.path(OPEN), tx)?;
            verb.set(TARGET, target)?;
            verb.set(DEFAULT_VERB, VERB)?;
            verb.set(CREATED, &created.to_string())?;
            Key::create(&self.path(COMMAND), tx)?.set("", &command(target))?;
        }
        if default.is_none() {
            self.key(SHELL, Some(tx))?
                .ok_or_else(conflict)?
                .set("", VERB)?;
        }
        Ok(true)
    }

    fn stage_delegate(&self, exe: &Path, enabled: bool, tx: &Transaction) -> Result<bool> {
        let Some(current) = self.registered(Some(tx))? else {
            return if enabled { Err(conflict()) } else { Ok(false) };
        };
        if current.target != exe {
            return Err(conflict());
        }
        if enabled
            && (!current.owns_default
                || self.default_verb(Some(tx))? != Some(true)
                || self.other_handler(Some(tx))?)
        {
            return Err(conflict());
        }
        if current.delegated == enabled {
            return Ok(false);
        }
        let key = self.key(COMMAND, Some(tx))?.ok_or_else(conflict)?;
        if enabled {
            key.set("DelegateExecute", super::admin::CLASS)?;
        } else {
            check(unsafe { RegDeleteValueW(key.0, wide("DelegateExecute").as_ptr()) })?;
        }
        Ok(true)
    }
    fn stage_remove(&self, expected: &Registration, tx: &Transaction) -> Result<()> {
        if self.registered(Some(tx))?.as_ref() != Some(expected) {
            return Err(conflict());
        }
        if expected.owns_default {
            let shell = self.key(SHELL, Some(tx))?.ok_or_else(conflict)?;
            if shell.matches("", VERB)? == Some(true) {
                check(unsafe { RegDeleteValueW(shell.0, wide("").as_ptr()) })?;
            }
        }
        Key::delete(&self.path(COMMAND), tx)?;
        Key::delete(&self.path(OPEN), tx)?;
        for (index, suffix) in PARENTS.iter().enumerate().rev() {
            if expected.created & (1 << index) != 0
                && let Some(key) = self.key(suffix, Some(tx))?
                && key.counts()? == (0, 0)
            {
                drop(key);
                Key::delete(&self.path(suffix), tx)?;
            }
        }
        Ok(())
    }
}

pub(crate) fn status() -> Result<Value> {
    USER.status(&target()?, None)
}

pub(super) fn binding() -> Result<Option<(PathBuf, bool)>> {
    Ok(USER.registered(None)?.map(|r| (r.target, r.delegated)))
}

pub(super) fn bound_to_self() -> Result<bool> {
    let here = target()?;
    Ok(binding()?.is_some_and(|(p, _)| p == here))
}

pub(super) fn delegate(enable: bool) -> Result<()> {
    if !crate::window_context::ordinary_client() {
        return Err(conflict());
    }
    let tx = Transaction::begin()?;
    let changed = USER.stage_delegate(&target()?, enable, &tx)?;
    tx.commit()?;
    if changed {
        notify()
    }
    Ok(())
}

pub(super) fn set(enabled: bool) -> Result<Value> {
    if !crate::window_context::ordinary_client() {
        return Err(conflict());
    }
    let target = target()?;
    let tx = Transaction::begin()?;
    let changed = if enabled {
        // The plain verb and its validated delegate must become visible together.
        let changed = USER.stage_enable(&target, &tx)?;
        USER.stage_delegate(&target, true, &tx)? || changed
    } else if let Some(prior) = USER.registered(Some(&tx))? {
        if prior.target != target && !prior.target.try_exists().is_ok_and(|exists| !exists) {
            return Err(conflict());
        }
        USER.stage_remove(&prior, &tx)?;
        true
    } else {
        false
    };
    tx.commit()?;
    if changed {
        notify();
    }
    USER.status(&target, None)
}

#[derive(Clone)]
pub(crate) struct Cleanup {
    exe: PathBuf,
    plan: Registration,
}

pub(crate) fn cleanup(exe: &Path) -> Result<Option<Cleanup>> {
    checked(exe)?;
    let Some(verb) = USER.key(OPEN, None)? else {
        return Ok(None);
    };
    if verb.matches(OWNER, ID)? != Some(true) {
        return Ok(None);
    }
    let Some(plan) = USER.registered(None)? else {
        return Ok(None);
    };
    if plan.target != exe && owned_launcher(exe).as_ref() != Some(&plan.target) {
        return Ok(None);
    }
    Ok(Some(Cleanup {
        exe: exe.to_owned(),
        plan,
    }))
}

impl Cleanup {
    pub(crate) fn stage(&self, tx: &Transaction) -> Result<()> {
        if self.plan.target != self.exe
            && owned_launcher(&self.exe).as_ref() != Some(&self.plan.target)
        {
            return Err(conflict());
        }
        // The optional machine component was withdrawn after the user's
        // uninstall confirmation. Accept only that exact ownership-preserving
        // transition. A path, marker or unrelated command change still fails.
        let mut expected = self.plan.clone();
        if expected.delegated && USER.registered(Some(tx))?.is_some_and(|r| !r.delegated) {
            expected.delegated = false;
        }
        USER.stage_remove(&expected, tx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\程序 文件\FileSkiff.exe";

    // Neither side maps to an actual association. The transaction always
    // rolls back, including when the test panics.
    fn isolated(run: impl FnOnce(&Registry<'_>, &Transaction)) {
        let root = format!(
            r"Software\FileSkiff.Direct.Test.{:016x}",
            getrandom::u64().unwrap()
        );
        let user = format!(r"{root}\User");
        let machine = format!(r"{root}\Machine");
        let registry = Registry {
            root: &user,
            machine_root: Some(&machine),
        };
        let tx = Transaction::begin().unwrap();
        Key::create_new(&root, &tx).unwrap().unwrap();
        run(&registry, &tx);
        drop(tx);
        assert!(Key::open(&root, None).unwrap().is_none());
    }

    #[test]
    fn install_is_idempotent_and_release_removes_only_created_containers() {
        isolated(|r, tx| {
            let current = std::env::current_exe().unwrap();
            let exe = current.as_path();
            assert!(r.stage_enable(exe, tx).unwrap());
            assert!(!r.stage_enable(exe, tx).unwrap());
            assert_eq!(r.default_verb(Some(tx)).unwrap(), Some(true));
            let cmd = r.key(COMMAND, Some(tx)).unwrap().unwrap();
            assert_eq!(
                cmd.read("").unwrap().unwrap(),
                format!(r#""{}" --fileskiff-browse "%1\.""#, exe.display())
            );
            drop(cmd);
            let own = r.registered(Some(tx)).unwrap().unwrap();
            assert!(
                r.stage_enable(Path::new(r"C:\other\FileSkiff.exe"), tx)
                    .is_err()
            );
            r.stage_remove(&own, tx).unwrap();
            for p in PARENTS {
                assert!(r.key(p, Some(tx)).unwrap().is_none());
            }
        });
    }

    fn legacy(r: &Registry<'_>, tx: &Transaction) -> Key {
        let shell = Key::create_new(&r.path(SHELL), tx).unwrap().unwrap();
        let verb = Key::create(&r.path(OPEN), tx).unwrap();
        verb.set(TARGET, EXE).unwrap();
        verb.set(CREATED, "0").unwrap();
        Key::create(&r.path(COMMAND), tx)
            .unwrap()
            .set("", &legacy_command(EXE))
            .unwrap();
        shell
    }

    #[test]
    fn only_the_owning_folder_command_can_use_or_remove_the_bridge() {
        isolated(|registry, tx| {
            let exe = Path::new(EXE);
            assert!(registry.stage_delegate(exe, true, tx).is_err());
            registry.stage_enable(exe, tx).unwrap();
            assert!(registry.stage_delegate(exe, true, tx).unwrap());
            assert!(!registry.stage_delegate(exe, true, tx).unwrap());
            let prior = registry.registered(Some(tx)).unwrap().unwrap();
            assert!(prior.delegated);
            assert!(
                registry
                    .stage_delegate(Path::new(r"C:\Other.exe"), false, tx)
                    .is_err()
            );
            assert!(registry.stage_delegate(exe, false, tx).unwrap());
            assert!(registry.stage_remove(&prior, tx).is_err());
            let cmd = registry.key(COMMAND, Some(tx)).unwrap().unwrap();
            cmd.set("DelegateExecute", "other").unwrap();
            assert!(registry.stage_delegate(exe, true, tx).is_err());
            assert!(registry.stage_delegate(exe, false, tx).is_err());
            assert_eq!(
                cmd.read("DelegateExecute").unwrap().as_deref(),
                Some("other")
            );
        });
    }

    #[test]
    fn explicit_enable_upgrades_102_without_modifying_neighboring_values() {
        isolated(|r, tx| {
            let shell = legacy(r, tx);
            let exe = Path::new(EXE);
            shell.set("Vendor", "preserve").unwrap();
            let old = r.registered(Some(tx)).unwrap().unwrap();
            assert!(!old.owns_default);
            assert_eq!(
                r.status(exe, Some(tx)).unwrap(),
                json!({"enabled":false,"stale":true,"conflict":false})
            );
            assert_eq!(shell.read("").unwrap(), None);
            assert!(r.stage_enable(exe, tx).unwrap());
            assert!(!r.stage_enable(exe, tx).unwrap());
            assert_eq!(
                r.status(exe, Some(tx)).unwrap(),
                json!({"enabled":true,"stale":false,"conflict":false})
            );
            assert_eq!(shell.matches("", VERB).unwrap(), Some(true));
            assert!(r.stage_remove(&old, tx).is_err());
            let new = r.registered(Some(tx)).unwrap().unwrap();
            assert!(new.owns_default);
            r.stage_remove(&new, tx).unwrap();
            assert_eq!(shell.read("").unwrap(), None);
            assert_eq!(shell.matches("Vendor", "preserve").unwrap(), Some(true));
        });
    }

    #[test]
    fn legacy_cannot_claim_an_existing_default_even_when_named_open() {
        isolated(|r, tx| {
            let shell = legacy(r, tx);
            shell.set("", VERB).unwrap();
            let old = r.registered(Some(tx)).unwrap().unwrap();
            assert!(r.stage_enable(Path::new(EXE), tx).is_err());
            r.stage_remove(&old, tx).unwrap();
            assert_eq!(shell.matches("", VERB).unwrap(), Some(true));
        });
    }

    #[test]
    fn foreign_verb_or_default_blocks_installation() {
        for suffix in [OPEN, r"Folder\shell\open", r"Folder\shell\explore"] {
            for machine in [false, true] {
                if machine && suffix.starts_with("Folder") {
                    continue;
                }
                isolated(|r, tx| {
                    let root = if machine {
                        r.machine_root.unwrap()
                    } else {
                        r.root
                    };
                    let path = format!(r"{root}\{suffix}");
                    Key::create_new(&path, tx)
                        .unwrap()
                        .unwrap()
                        .set("Other", "keep")
                        .unwrap();
                    assert!(r.stage_enable(Path::new(EXE), tx).is_err());
                    assert_eq!(
                        Key::open(&path, Some(tx))
                            .unwrap()
                            .unwrap()
                            .matches("Other", "keep")
                            .unwrap(),
                        Some(true)
                    );
                });
            }
        }
        for name in ["", "none", "open", "OtherApp"] {
            isolated(|r, tx| {
                let key = Key::create_new(&r.path(SHELL), tx).unwrap().unwrap();
                key.set("", name).unwrap();
                assert!(r.stage_enable(Path::new(EXE), tx).is_err());
                assert_eq!(key.matches("", name).unwrap(), Some(true));
            });
        }
    }

    #[test]
    fn shared_menu_and_new_default_survive_removal() {
        isolated(|r, tx| {
            let shell = Key::create_new(&r.path(SHELL), tx).unwrap().unwrap();
            let menu = Key::create_new(&r.path(r"Directory\shell\FileSkiff.Menu"), tx)
                .unwrap()
                .unwrap();
            r.stage_enable(Path::new(EXE), tx).unwrap();
            let own = r.registered(Some(tx)).unwrap().unwrap();
            shell.set("", "OtherApp").unwrap();
            menu.set("Vendor", "keep").unwrap();
            assert!(r.stage_enable(Path::new(EXE), tx).is_err());
            r.stage_remove(&own, tx).unwrap();
            assert_eq!(shell.matches("", "OtherApp").unwrap(), Some(true));
            assert_eq!(menu.matches("Vendor", "keep").unwrap(), Some(true));
            assert!(r.registered(Some(tx)).unwrap().is_none());
        });
    }

    #[test]
    fn cleanup_rechecks_shape_path_and_owner() {
        isolated(|r, tx| {
            r.stage_enable(Path::new(EXE), tx).unwrap();
            let own = r.registered(Some(tx)).unwrap().unwrap();
            let verb = r.key(OPEN, Some(tx)).unwrap().unwrap();
            verb.set(DEFAULT_VERB, "AnotherApp").unwrap();
            assert!(r.stage_remove(&own, tx).is_err());
            assert!(r.stage_enable(Path::new(EXE), tx).is_err());
            assert_eq!(r.default_verb(Some(tx)).unwrap(), Some(true));
            assert_eq!(
                verb.matches(DEFAULT_VERB, "AnotherApp").unwrap(),
                Some(true)
            );
        });
        for (key, value) in [("", "redirected"), (OWNER, "unrelated"), ("custom", "keep")] {
            isolated(|r, tx| {
                r.stage_enable(Path::new(EXE), tx).unwrap();
                let own = r.registered(Some(tx)).unwrap().unwrap();
                let cmd = r.key(COMMAND, Some(tx)).unwrap().unwrap();
                cmd.set(key, value).unwrap();
                assert!(r.stage_remove(&own, tx).is_err());
                assert_eq!(r.default_verb(Some(tx)).unwrap(), Some(true));
                assert_eq!(cmd.matches(key, value).unwrap(), Some(true));
            });
        }
    }
}
