//! Opt-in Explorer integration. Archive associations never force a default.
//! Keep the old three locations readable for safe migration and uninstall.
pub(crate) mod admin;
pub(crate) mod association;
mod cascade;
pub(crate) mod direct;
pub(crate) mod restore;
pub(crate) mod selection;
use crate::i18n::t;
use crate::user_registry::{Key, Transaction, check, failure, wide};
pub(crate) use cascade::{choices, references};
use serde_json::{Value, json};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyTransactedW, RegQueryInfoKeyW, RegQueryValueExW,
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

// Only labels shipped by FileSkiff may follow an action update. A customized
// label is left intact even if both ownership markers still match.
const SHIPPED_LABELS: [&str; 5] = [
    "用青屿打开此目录",
    "Open in FileSkiff",
    "用青嶼開啟此目錄",
    "FileSkiff で開く",
    "FileSkiff에서 열기",
];

fn conflict() -> String {
    t(
        "同名右键项含其他程序的内容，未作更改。",
        "A matching menu entry contains data from another application. No changes were made.",
    )
    .into()
}

impl Key {
    fn create(path: &str, tx: &Transaction) -> Result<Self> {
        let key = Self::create_new(path, tx)?.ok_or_else(conflict)?;
        key.set(OWNER, ID)?;
        Ok(key)
    }

    fn delete(path: &str, tx: &Transaction) -> Result<()> {
        // No recursive deletion. The transaction fails if any children remain.
        check(unsafe {
            RegDeleteKeyTransactedW(HKEY_CURRENT_USER, wide(path).as_ptr(), 0, 0, tx.0, null())
        })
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

    #[cfg(test)]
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

// An automatic upgrade must not use the interactive repair path. In
// particular it may never create a missing verb, replace a label, or repair
// a partial or customized registration.
pub(crate) struct Upgrade {
    previous: String,
    labels: [Option<&'static str>; TARGETS.len()],
    menu: Option<cascade::Plan>,
    association: Option<association::Upgrade>,
}

impl Menu<'_> {
    fn upgrade_entry(
        &self,
        class: &str,
        argument: &str,
        tx: Option<&Transaction>,
    ) -> Result<Option<(Key, Key, &'static str)>> {
        let path = self.path(class);
        let Some(verb) = Key::open(&path, tx)? else {
            return Ok(None);
        };
        let icon = format!(r#""{}",0"#, self.exe);
        if verb.matches("Icon", &icon)? != Some(true) {
            return Ok(None);
        }
        let Some(cmd) = Key::open(&format!(r"{path}\command"), tx)? else {
            return Ok(None);
        };
        if cmd.inspect(&[("", &self.command(argument))], 0)? != Entry::Current {
            return Ok(None);
        }
        for label in SHIPPED_LABELS {
            if verb.matches("MUIVerb", label)? == Some(true) {
                let fields = [
                    ("MUIVerb", label),
                    ("Icon", icon.as_str()),
                    ("NeverDefault", ""),
                ];
                if verb.inspect(&fields, 1)? == Entry::Current {
                    return Ok(Some((verb, cmd, label)));
                }
                break;
            }
        }
        Ok(None)
    }

    fn upgrade_plan(&self, tx: Option<&Transaction>) -> Result<Option<Upgrade>> {
        let mut labels = [None; TARGETS.len()];
        for (slot, (class, arg)) in labels.iter_mut().zip(TARGETS) {
            *slot = self
                .upgrade_entry(class, arg, tx)?
                .map(|(_, _, label)| label);
        }
        Ok(labels.iter().any(Option::is_some).then(|| Upgrade {
            previous: self.exe.to_owned(),
            labels,
            menu: None,
            association: None,
        }))
    }

    fn stage_upgrade(&self, plan: &Upgrade, tx: &Transaction) -> Result<()> {
        let old = Menu {
            root: self.root,
            exe: &plan.previous,
        };
        for ((class, arg), expected) in TARGETS.into_iter().zip(plan.labels) {
            let Some(expected) = expected else { continue };
            let Some((verb, cmd, label)) = old.upgrade_entry(class, arg, Some(tx))? else {
                return Err(conflict());
            };
            if label != expected {
                return Err(conflict());
            }
            verb.set("Icon", &format!(r#""{}",0"#, self.exe))?;
            cmd.set("", &self.command(arg))?;
        }
        Ok(())
    }
}

impl Upgrade {
    pub(crate) fn for_package(path: &std::path::Path) -> Result<Option<Self>> {
        let exe = path.to_str().ok_or_else(conflict)?;
        let legacy = Menu { root: CLASSES, exe }.upgrade_plan(None)?;
        let menu = cascade::owned(CLASSES, exe).ok().flatten();
        let association = association::Upgrade::for_package(path)?;
        if legacy.is_none() && menu.is_none() && association.is_none() {
            return Ok(None);
        }
        Ok(Some(Self {
            previous: exe.to_owned(),
            labels: legacy.map(|p| p.labels).unwrap_or_default(),
            menu,
            association,
        }))
    }

    pub(crate) fn stage(&self, next: &std::path::Path, tx: &Transaction) -> Result<()> {
        let exe = next.to_str().ok_or_else(conflict)?;
        if let Some(menu) = &self.menu {
            menu.stage(CLASSES, Some(next), tx)?;
        }
        if let Some(assoc) = &self.association {
            assoc.stage(next, tx)?;
        }
        Menu { root: CLASSES, exe }.stage_upgrade(self, tx)
    }
}

// An installation may share the menu namespace with another copy.
// Keep the exact set of checked entries in the plan. Never use update(false)
// here: settings intentionally allows removing registrations for older EXEs.
#[derive(Clone)]
pub(crate) struct Cleanup {
    exe: String,
    mask: u8,
    restore: Option<String>,
    menu: Option<cascade::Plan>,
    association: Option<association::Cleanup>,
}

impl Menu<'_> {
    fn uninstall_entry(
        &self,
        class: &str,
        argument: &str,
        tx: Option<&Transaction>,
    ) -> Result<Entry> {
        let path = self.path(class);
        let Some(verb) = Key::open(&path, tx)? else {
            return Ok(Entry::Missing);
        };
        let Some(command) = Key::open(&format!(r"{path}\command"), tx)? else {
            return Ok(Entry::Conflict);
        };
        // An interface language change can legitimately change the label. The
        // two owner markers, executable path, arguments and key shape must agree.
        let mut label = [0u16; 512];
        let mut size = size_of_val(&label) as u32;
        let mut kind = 0;
        let result = unsafe {
            RegQueryValueExW(
                verb.0,
                wide("MUIVerb").as_ptr(),
                null(),
                &mut kind,
                label.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if result != ERROR_SUCCESS || kind != REG_SZ || size < 4 || !size.is_multiple_of(2) {
            return Ok(Entry::Conflict);
        }
        let Some(label) = String::from_utf16(&label[..size as usize / 2 - 1])
            .ok()
            .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        else {
            return Ok(Entry::Conflict);
        };
        let icon = format!(r#""{}",0"#, self.exe);
        let fields = [
            ("MUIVerb", label.as_str()),
            ("Icon", icon.as_str()),
            ("NeverDefault", ""),
        ];
        if verb.inspect(&fields, 1)? == Entry::Current
            && command.inspect(&[("", &self.command(argument))], 0)? == Entry::Current
        {
            Ok(Entry::Current)
        } else {
            Ok(Entry::Conflict)
        }
    }

    fn cleanup_mask(&self, tx: Option<&Transaction>) -> Result<(u8, bool)> {
        let mut mask = 0;
        let mut skipped = false;
        for (i, (class, arg)) in TARGETS.iter().enumerate() {
            match self.uninstall_entry(class, arg, tx)? {
                Entry::Current => mask |= 1 << i,
                Entry::Missing => {}
                _ => skipped = true,
            }
        }
        Ok((mask, skipped))
    }

    fn stage_cleanup(&self, mask: u8, tx: &Transaction) -> Result<()> {
        for (i, (class, arg)) in TARGETS.iter().enumerate() {
            if mask & (1 << i) == 0 {
                continue;
            }
            if self.uninstall_entry(class, arg, Some(tx))? != Entry::Current {
                return Err(crate::integration_cleanup::changed());
            }
            let path = self.path(class);
            Key::delete(&format!(r"{path}\command"), tx)?;
            Key::delete(&path, tx)?;
        }
        Ok(())
    }
}

pub(crate) fn cleanup(exe: &std::path::Path) -> Result<(Option<Cleanup>, bool)> {
    let (association, assoc_skipped) = association::cleanup(exe).unwrap_or((None, true));
    let restore = restore::cleanup_target(exe);
    let restore_skipped = restore.is_err();
    let restore = restore.unwrap_or_default();
    let exe = exe
        .to_str()
        .ok_or_else(crate::integration_cleanup::changed)?;
    let (mask, skipped) = Menu { root: CLASSES, exe }.cleanup_mask(None)?;
    let menu = cascade::owned(CLASSES, exe);
    let menu_skipped = menu.is_err();
    let menu = menu.unwrap_or_default();
    Ok((
        (mask != 0 || restore.is_some() || menu.is_some() || association.is_some()).then(|| {
            Cleanup {
                exe: exe.to_string(),
                mask,
                restore,
                menu,
                association,
            }
        }),
        skipped || restore_skipped || assoc_skipped || menu_skipped,
    ))
}

impl Cleanup {
    pub(crate) fn stage(&self, tx: &Transaction) -> Result<()> {
        if let Some(menu) = &self.menu {
            menu.stage(CLASSES, None, tx)?;
        }
        if let Some(assoc) = &self.association {
            assoc.stage(tx)?;
        }
        if let Some(exe) = &self.restore {
            restore::remove_checked(exe, tx)?;
        }
        Menu {
            root: CLASSES,
            exe: &self.exe,
        }
        .stage_cleanup(self.mask, tx)
    }
}

pub(crate) fn notify() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED as i32, SHCNF_IDLIST, null(), null()) };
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
    cascade::status(&Menu {
        root: CLASSES,
        exe: &exe,
    })
}

pub fn set(enabled: bool, items: Option<Vec<String>>) -> Result<Value> {
    let exe = application()?;
    let menu = Menu {
        root: CLASSES,
        exe: &exe,
    };
    cascade::set(&menu, enabled, items)
}

pub(crate) fn migrate_legacy() {
    let Ok(exe) = application() else { return };
    let menu = Menu {
        root: CLASSES,
        exe: &exe,
    };
    if crate::window_context::ordinary_client() {
        let _ = cascade::migrate(&menu);
    }
}

fn run_selection(action: &str, paths: Vec<String>) -> Result<()> {
    if paths.is_empty() || paths.iter().any(|s| !std::path::Path::new(s).is_absolute()) {
        return Err(conflict());
    }
    let mut args: Vec<String> = match action {
        "split" => {
            if paths.len() != 2 || paths.iter().any(|s| !std::path::Path::new(s).is_dir()) {
                return Err(t(
                    "请选择两个文件夹进行双栏浏览。",
                    "Select two folders for split view.",
                )
                .into());
            }
            vec!["--open".into(), "--split".into(), "--new-window".into()]
        }
        "locate" => vec!["--select".into(), "--reuse".into()],
        "zip" | "7z" | "shelf" | "transfer" | "rename" => {
            vec!["--shell-action".into(), action.into()]
        }
        _ => return Err(conflict()),
    };
    args.extend(paths);
    let code = crate::automation::run(args);
    if code != 0 && matches!(action, "split" | "locate") {
        return Err(t("无法打开选择的项目。", "Could not open the selected items.").into());
    }
    Ok(())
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
    fn legacy_migration_is_idempotent_and_respects_disabled_menus() {
        let scratch = Scratch::new();
        let menu = scratch.menu();
        cascade::migrate(&menu).unwrap();
        assert_eq!(cascade::status(&menu).unwrap()["enabled"], false);
        menu.update(true).unwrap();
        cascade::migrate(&menu).unwrap();
        assert_eq!(menu.status().unwrap()["enabled"], false);
        assert_eq!(cascade::status(&menu).unwrap()["enabled"], true);
        cascade::set(&menu, false, None).unwrap();
        cascade::migrate(&menu).unwrap();
        assert_eq!(cascade::status(&menu).unwrap()["enabled"], false);
    }

    #[test]
    fn cascade_migrates_without_changing_the_default_or_other_apps() {
        let scratch = Scratch::new();
        let menu = scratch.menu();
        assert!(menu.update(true).unwrap());
        let parent = format!(r"{}\Directory\shell", menu.root);
        let tx = Transaction::begin().unwrap();
        let k = Key::open(&parent, Some(&tx)).unwrap().unwrap();
        k.set("", "OtherApp").unwrap();
        drop(k);
        tx.commit().unwrap();
        let ids: Vec<_> = choices()
            .into_iter()
            .map(|(_, id, _)| id.to_owned())
            .collect();
        let all = cascade::set(&menu, true, Some(ids.clone())).unwrap();
        assert_eq!(all["menuItems"], json!(ids));
        assert_eq!(all["enabled"], true);
        assert_eq!(menu.status().unwrap()["enabled"], false);
        let prev = cascade::owned(menu.root, EXE).unwrap().unwrap();
        let next = std::path::Path::new(r"C:\test\FileSkiff.exe");
        let tx = Transaction::begin().unwrap();
        prev.stage(menu.root, Some(next), &tx).unwrap();
        tx.commit().unwrap();
        assert!(cascade::owned(menu.root, EXE).unwrap().is_none());
        let menu = Menu {
            root: menu.root,
            exe: next.to_str().unwrap(),
        };
        let few: Vec<String> = vec!["preview".into(), "open".into()];
        let applied = cascade::set(&menu, true, Some(few.clone())).unwrap();
        assert_eq!(applied["menuItems"], json!(few));
        assert_eq!(applied["enabled"], true);
        assert!(cascade::set(&menu, true, Some(vec!["made-up".into()])).is_err());
        let off = cascade::set(&menu, false, None).unwrap();
        assert_eq!(off["enabled"], false);
        assert_eq!(off["menuItems"], json!(few));
        for c in ["Directory", "Drive", "*", r"Directory\Background"] {
            assert!(
                Key::open(&format!(r"{}\{c}\shell\FileSkiff.Menu", menu.root), None)
                    .unwrap()
                    .is_none()
            );
        }
        assert_eq!(
            cascade::set(&menu, true, None).unwrap()["menuItems"],
            json!(few)
        );
        let tx = Transaction::begin().unwrap();
        cascade::owned(menu.root, menu.exe)
            .unwrap()
            .unwrap()
            .stage(menu.root, None, &tx)
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(
            Key::open(&parent, None)
                .unwrap()
                .unwrap()
                .read("")
                .unwrap()
                .as_deref(),
            Some("OtherApp")
        );
    }

    #[test]
    fn cascade_refuses_foreign_items_before_disabling() {
        let scratch = Scratch::new();
        let menu = scratch.menu();
        cascade::set(&menu, true, None).unwrap();
        let path = format!(r"{}\Drive\shell\FileSkiff.Menu", menu.root);
        let tx = Transaction::begin().unwrap();
        Key::open(&path, Some(&tx))
            .unwrap()
            .unwrap()
            .set("Extra", "preserve")
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(cascade::status(&menu).unwrap()["conflict"], true);
        assert!(cascade::set(&menu, false, None).is_err());
        assert_eq!(
            Key::open(&path, None)
                .unwrap()
                .unwrap()
                .read("Extra")
                .unwrap()
                .as_deref(),
            Some("preserve")
        );
    }

    #[test]
    fn upgrades_only_existing_owned_verbs_and_keeps_each_label() {
        let root = format!("{TEST_PREFIX}{:016x}", getrandom::u64().unwrap());
        let tx = Transaction::begin().unwrap();
        let previous = Menu {
            root: &root,
            exe: EXE,
        };
        let current = Menu {
            root: &root,
            exe: r"C:\应用 程序\新版.exe",
        };
        assert!(previous.upgrade_plan(Some(&tx)).unwrap().is_none());
        // No Drive verb. The two existing locations have different languages.
        for (i, (class, arg)) in TARGETS.into_iter().take(2).enumerate() {
            previous.entry(class, arg, Some((&tx, true))).unwrap();
            Key::open(&previous.path(class), Some(&tx))
                .unwrap()
                .unwrap()
                .set("MUIVerb", SHIPPED_LABELS[i + 2])
                .unwrap();
        }
        let plan = previous.upgrade_plan(Some(&tx)).unwrap().unwrap();
        current.stage_upgrade(&plan, &tx).unwrap();
        assert!(previous.upgrade_plan(Some(&tx)).unwrap().is_none());
        let labels = current.upgrade_plan(Some(&tx)).unwrap().unwrap().labels;
        assert_eq!(
            labels,
            [Some(SHIPPED_LABELS[2]), Some(SHIPPED_LABELS[3]), None]
        );
        assert!(
            Key::open(&current.path("Drive"), Some(&tx))
                .unwrap()
                .is_none()
        );
        drop(tx);
        assert!(Key::open(&root, None).unwrap().is_none());
    }

    #[test]
    fn customized_verbs_are_ignored_and_changes_during_upgrade_abort() {
        let root = format!("{TEST_PREFIX}{:016x}", getrandom::u64().unwrap());
        let tx = Transaction::begin().unwrap();
        let previous = Menu {
            root: &root,
            exe: EXE,
        };
        let current = Menu {
            root: &root,
            exe: r"C:\程序\FileSkiff.exe",
        };
        for (class, arg) in TARGETS {
            previous.entry(class, arg, Some((&tx, true))).unwrap();
        }
        let plan = previous.upgrade_plan(Some(&tx)).unwrap().unwrap();
        let set = |i: usize, suffix: &str, name: &str, value: &str| {
            Key::open(&(previous.path(TARGETS[i].0) + suffix), Some(&tx))
                .unwrap()
                .unwrap()
                .set(name, value)
                .unwrap();
        };
        set(0, "", "MUIVerb", "Custom menu");
        set(1, r"\command", "", r#""C:\Other.exe" "%1""#);
        set(2, "", "Icon", r#""C:\Other.exe",0"#);
        assert!(previous.upgrade_plan(Some(&tx)).unwrap().is_none());
        assert!(current.stage_upgrade(&plan, &tx).is_err());
        set(0, "", "MUIVerb", SHIPPED_LABELS[0]);
        set(1, r"\command", "", &previous.command("%1"));
        set(2, "", "Icon", &format!(r#""{EXE}",0"#));
        assert!(previous.upgrade_plan(Some(&tx)).unwrap().is_some());
        set(0, "", OWNER, "foreign");
        set(1, r"\command", OWNER, "foreign");
        set(2, "", "custom", "keep");
        assert!(previous.upgrade_plan(Some(&tx)).unwrap().is_none());
        drop(tx);
        assert!(Key::open(&root, None).unwrap().is_none());
    }

    #[test]
    fn cleanup_menu_preserves_other_installations_and_unexpected_values() {
        let scratch = format!("{TEST_PREFIX}{:016x}", getrandom::u64().unwrap());
        let tx = Transaction::begin().unwrap();
        let first = Menu {
            root: &scratch,
            exe: EXE,
        };
        let other = Menu {
            root: &scratch,
            exe: r"C:\Elsewhere\FileSkiff.exe",
        };
        for (i, (class, arg)) in TARGETS.iter().enumerate() {
            let writer = if i == 2 { &other } else { &first };
            writer.entry(class, arg, Some((&tx, true))).unwrap();
        }
        let lease = Some(&tx);
        assert_eq!(first.cleanup_mask(lease).unwrap(), (3, true));
        let changed = format!(r"{}\command", first.path("Directory"));
        Key::open(&changed, lease)
            .unwrap()
            .unwrap()
            .set("extra", "unrelated")
            .unwrap();
        assert_eq!(first.cleanup_mask(lease).unwrap(), (1, true));
        let label = first.path(TARGETS[0].0);
        Key::open(&label, lease)
            .unwrap()
            .unwrap()
            .set("MUIVerb", "Ordner öffnen")
            .unwrap();
        assert_eq!(first.cleanup_mask(lease).unwrap(), (1, true));
        first.stage_cleanup(1, &tx).unwrap();
        assert!(Key::open(&label, lease).unwrap().is_none());
        assert_eq!(other.cleanup_mask(lease).unwrap(), (4, true));
        assert!(
            Key::open(&changed, lease)
                .unwrap()
                .unwrap()
                .matches("extra", "unrelated")
                .unwrap()
                .unwrap()
        );
        // Never commit. The real Classes tree is not touched.
        drop(tx);
        assert!(Key::open(&scratch, None).unwrap().is_none());
    }

    #[test]
    fn cleanup_menu_refuses_a_retargeted_command_even_if_its_owner_is_unchanged() {
        let root = format!("{TEST_PREFIX}{:016x}", getrandom::u64().unwrap());
        let tx = Transaction::begin().unwrap();
        let menu = Menu {
            root: &root,
            exe: EXE,
        };
        menu.entry("Directory", "%1", Some((&tx, true))).unwrap();
        let mask = menu.cleanup_mask(Some(&tx)).unwrap().0;
        assert_eq!(mask, 2);
        let command = Key::open(&format!(r"{}\command", menu.path("Directory")), Some(&tx))
            .unwrap()
            .unwrap();
        command.set("", r#""D:\Other.exe" "%1""#).unwrap();
        drop(command);
        assert!(menu.stage_cleanup(mask, &tx).is_err());
        drop(tx);
        assert!(Key::open(&root, None).unwrap().is_none());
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
